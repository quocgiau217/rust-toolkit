/* rust-toolkit dashboard — vanilla JS, no build step. See docs/SPEC-dashboard.md (task 9).
 * Server/file data is only ever inserted with textContent / text nodes, never innerHTML. */
(function () {
  'use strict';

  // ---------- Formatting ----------

  var nf = new Intl.NumberFormat('vi-VN');
  var nf1 = new Intl.NumberFormat('vi-VN', { minimumFractionDigits: 1, maximumFractionDigits: 1 });
  var nf2 = new Intl.NumberFormat('vi-VN', { minimumFractionDigits: 2, maximumFractionDigits: 2 });
  var nfPlain = new Intl.NumberFormat('vi-VN', { useGrouping: false, maximumFractionDigits: 0 });

  function fmtNum(n) { return nf.format(Number(n) || 0); }
  function fmtInt(n) { return nf.format(Math.round(Number(n) || 0)); }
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
  var CIRCLE6 = 'M8 2a6 6 0 1 0 0 12A6 6 0 0 0 8 2z';
  var ICONS = {
    check: ['M3.5 8.5l3 3 6-7'],
    trash: ['M2.5 4.5h11', 'M6.5 4.5V2.75h3V4.5', 'M4 4.5l.75 9h6.5l.75-9', 'M6.75 7v4', 'M9.25 7v4'],
    close: ['M4.5 4.5l7 7', 'M11.5 4.5l-7 7'],
    list: ['M6 4h7.5', 'M6 8h7.5', 'M6 12h7.5', 'M2.75 4h.01', 'M2.75 8h.01', 'M2.75 12h.01'],
    'circle-check': [CIRCLE6, 'M5.5 8.25l1.75 1.75 3.25-3.5'],
    database: [
      'M2.75 4c0-1.1 2.35-2 5.25-2s5.25.9 5.25 2-2.35 2-5.25 2-5.25-.9-5.25-2z',
      'M2.75 4v8c0 1.1 2.35 2 5.25 2s5.25-.9 5.25-2V4',
      'M2.75 8c0 1.1 2.35 2 5.25 2s5.25-.9 5.25-2'
    ],
    clock: [CIRCLE6, 'M8 4.75V8l2.25 1.5'],
    target: [CIRCLE6, 'M8 5a3 3 0 1 0 0 6A3 3 0 0 0 8 5z', 'M8 8h.01'],
    files: ['M6 2h3.75l2.75 2.75V11a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V3a1 1 0 0 1 1-1z', 'M9.5 2v3h3', 'M3 4.5V13a1 1 0 0 0 1 1h6'],
    'file-text': [
      'M9.5 1.75h-5a1 1 0 0 0-1 1v10.5a1 1 0 0 0 1 1h7a1 1 0 0 0 1-1V4.75z',
      'M9.5 1.75v3h3', 'M5.75 8.5h4.5', 'M5.75 11h4.5'
    ],
    download: ['M8 2.5v8', 'M4.75 7.5 8 10.75l3.25-3.25', 'M2.75 13.5h10.5'],
    plus: ['M8 3.5v9', 'M3.5 8h9'],
    spinner: ['M8 2a6 6 0 1 0 6 6']
  };

  function icon(name, size, extraClass) {
    var svg = document.createElementNS(SVG_NS, 'svg');
    var px = String(size || 16);
    var attrs = {
      viewBox: '0 0 16 16', width: px, height: px, fill: 'none', stroke: 'currentColor',
      'stroke-width': '1.75', 'stroke-linecap': 'round', 'stroke-linejoin': 'round',
      'aria-hidden': 'true', focusable: 'false', 'class': extraClass ? 'icon ' + extraClass : 'icon'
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

  // Local browser history: inputs stay on this device; only output files,
  // compact reports, and reusable settings are persisted.
  var PersistentHistory = (function () {
    var database;
    function open() {
      if (database) return database;
      database = new Promise(function (resolve, reject) {
        if (!window.indexedDB) { reject(new Error('Lưu trữ cục bộ không khả dụng.')); return; }
        var request = indexedDB.open('rust-toolkit-history', 1);
        request.onupgradeneeded = function () {
          if (!request.result.objectStoreNames.contains('jobs')) request.result.createObjectStore('jobs', { keyPath: 'id' });
        };
        request.onsuccess = function () { resolve(request.result); };
        request.onerror = function () { reject(request.error); };
      });
      return database;
    }
    function list(kind) {
      return open().then(function (db) {
        return new Promise(function (resolve, reject) {
          var request = db.transaction('jobs', 'readonly').objectStore('jobs').getAll();
          request.onsuccess = function () {
            resolve(request.result.filter(function (item) { return item.kind === kind; }).sort(function (a, b) { return b.created_at - a.created_at; }));
          };
          request.onerror = function () { reject(request.error); };
        });
      });
    }
    function add(item) {
      item.id = Date.now().toString(36) + '-' + Math.random().toString(36).slice(2);
      item.created_at = Date.now();
      return open().then(function (db) {
        return new Promise(function (resolve, reject) {
          var tx = db.transaction('jobs', 'readwrite');
          tx.objectStore('jobs').put(item);
          tx.oncomplete = function () { resolve(); };
          tx.onerror = function () { reject(tx.error); };
          tx.onabort = function () { reject(tx.error); };
        });
      }).then(function () {
        return list(item.kind);
      }).then(function (items) {
        var remove = items.slice(15);
        if (!remove.length) return;
        return open().then(function (db) {
          var tx = db.transaction('jobs', 'readwrite');
          remove.forEach(function (entry) { tx.objectStore('jobs').delete(entry.id); });
        });
      });
    }
    return { list: list, add: add };
  })();

  function downloadBlob(blob, filename) {
    var url = URL.createObjectURL(blob);
    var link = el('a', { href: url, download: filename });
    document.body.appendChild(link);
    link.click();
    link.remove();
    window.setTimeout(function () { URL.revokeObjectURL(url); }, 30000);
  }

  function vscodeUri(path, line) {
    var normalized = String(path).replace(/\\/g, '/');
    if (normalized.indexOf('//?/') === 0) normalized = normalized.slice(4);
    return 'vscode://file/' + encodeURI(normalized) + ':' + encodeURIComponent(line);
  }

  // ---------- Motion (UI v2) ----------

  var reducedMotion = window.matchMedia ? window.matchMedia('(prefers-reduced-motion: reduce)') : null;
  function motionOff() { return !!(reducedMotion && reducedMotion.matches); }

  function easeOutCubic(t) { return 1 - Math.pow(1 - t, 3); }

  /** Count node's text up from 0 to `to` over 500ms; always ends on exactly fmt(to). */
  function countUp(node, to, fmt) {
    var finalText = fmt(to);
    node.textContent = finalText;
    if (motionOff() || !(to > 0) || typeof requestAnimationFrame !== 'function') return;
    var start = null;
    var done = false;
    function finish() {
      if (done) return;
      done = true;
      node.textContent = finalText;
    }
    function frame(now) {
      if (done) return;
      if (start === null) start = now;
      var t = (now - start) / 500;
      if (t >= 1) { finish(); return; }
      node.textContent = fmt(to * easeOutCubic(t));
      requestAnimationFrame(frame);
    }
    node.textContent = fmt(0);
    requestAnimationFrame(frame);
    setTimeout(finish, 700); // guarantees the exact final text even if frames are throttled
  }

  /** Stat tile: icon chip + label, counted-up value, optional sub-line. value = {to, fmt}. */
  function statTile(iconName, label, value, sub) {
    var valueNode = el('div', { 'class': 'stat-value' });
    countUp(valueNode, Number(value.to) || 0, value.fmt);
    return el('div', { 'class': 'stat' },
      el('div', { 'class': 'stat-label' },
        el('span', { 'class': 'stat-chip', 'aria-hidden': 'true' }, icon(iconName)),
        el('span', { text: label })
      ),
      valueNode,
      sub ? el('div', { 'class': 'stat-sub', text: sub }) : null
    );
  }

  /** Fade/slide in the direct children of a result area, 30ms stagger (capped). */
  function reveal(container) {
    container.classList.add('reveal');
    Array.prototype.forEach.call(container.children, function (c, i) {
      c.style.setProperty('--i', String(Math.min(i, 10)));
    });
  }

  function skeleton() {
    return el('div', { 'class': 'skeleton-group', 'aria-hidden': 'true' },
      el('div', { 'class': 'skeleton' }),
      el('div', { 'class': 'skeleton' }),
      el('div', { 'class': 'skeleton' })
    );
  }

  // ---------- HTTP ----------

  var NET_ERR = 'Không kết nối được server.';
  function accessToken() {
    try { return sessionStorage.getItem('rust-toolkit-token') || ''; } catch (_) { return ''; }
  }
  (function setupAccessToken() {
    var input = $('access-token'); var save = $('access-token-save');
    if (!input || !save) return;
    input.value = accessToken();
    save.addEventListener('click', function () {
      try { if (input.value) sessionStorage.setItem('rust-toolkit-token', input.value); else sessionStorage.removeItem('rust-toolkit-token'); } catch (_) {}
      save.textContent = 'Đã lưu'; setTimeout(function () { save.textContent = 'Lưu'; }, 1200);
    });
  })();

  /** fetch wrapper: network failure -> NET_ERR; non-2xx -> server's {"error"} message. */
  function apiFetch(url, opts) {
    opts = opts || {};
    opts.headers = Object.assign({}, opts.headers || {});
    if (accessToken()) opts.headers.Authorization = 'Bearer ' + accessToken();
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

  /** Upload with real byte progress; aborting closes the request so the server
   * drops its cancellation guard and signals the blocking worker to stop. */
  function apiUpload(url, body, signal, onProgress, responseType) {
    return new Promise(function (resolve, reject) {
      var xhr = new XMLHttpRequest();
      xhr.open('POST', url);
      if (accessToken()) xhr.setRequestHeader('Authorization', 'Bearer ' + accessToken());
      xhr.responseType = responseType || 'json';
      xhr.upload.onprogress = function (e) {
        if (e.lengthComputable) onProgress(e.loaded, e.total);
      };
      xhr.upload.onload = function () { onProgress(null, null); };
      xhr.onload = function () {
        if (xhr.status >= 200 && xhr.status < 300) { resolve(xhr); return; }
        var data = xhr.responseType === 'json' ? xhr.response : null;
        if (!data && xhr.responseText) { try { data = JSON.parse(xhr.responseText); } catch (_) {} }
        reject(new Error(data && data.error || 'Server trả về lỗi ' + xhr.status + '.'));
      };
      xhr.onerror = function () { reject(new Error(NET_ERR)); };
      xhr.onabort = function () { reject(new DOMException('Đã hủy tác vụ.', 'AbortError')); };
      if (signal.aborted) { xhr.abort(); return; }
      signal.addEventListener('abort', function () { xhr.abort(); }, { once: true });
      xhr.send(body);
    });
  }

  function jsonBody(method, payload) {
    return { method: method, headers: { 'content-type': 'application/json' }, body: JSON.stringify(payload) };
  }

  /** Busy state: button shows a spinner + "Đang xử lý…", aria-busy, repeat clicks ignored while lock.busy.
   * If `output` is given, it shows skeleton blocks until the task renders (restored on failure). */
  function runBusy(btn, lock, labelFn, task, output, cancellable) {
    if (lock.busy) return;
    lock.busy = true;
    var lead = btn.querySelector('.icon:not(.spinner)');
    btn.setAttribute('aria-busy', 'true');
    btn.replaceChildren(icon('spinner', 14, 'spinner'), document.createTextNode('Đang xử lý…'));
    var prev = null;
    var skel = null;
    var controller = new AbortController();
    lock.controller = controller;
    var cancel = null;
    var progress = null;
    if (cancellable) {
      cancel = el('button', { type: 'button', 'class': 'btn btn-secondary cancel-button', text: 'Hủy tác vụ', onclick: function () {
        cancel.disabled = true;
        cancel.textContent = 'Đang dừng…';
        controller.abort();
      } });
      progress = el('progress', { 'class': 'operation-progress', max: '100', value: '0', 'aria-label': 'Tiến trình tải lên' });
      btn.after(el('div', { 'class': 'operation-status', role: 'status', 'aria-live': 'polite' }, progress, cancel));
    }
    lock.progress = function (loaded, total) {
      if (!progress) return;
      if (loaded === null) {
        progress.removeAttribute('value');
        progress.setAttribute('aria-label', 'Đang xử lý trên máy');
      } else {
        progress.max = total;
        progress.value = loaded;
        progress.setAttribute('aria-label', 'Đã tải lên ' + fmtPct(loaded / total * 100));
      }
    };
    if (output) {
      prev = Array.prototype.slice.call(output.childNodes);
      skel = skeleton();
      output.replaceChildren(skel);
    }
    Promise.resolve()
      .then(function () { return task(controller.signal, lock.progress); })
      .catch(function () { /* errors are rendered by the task itself */ })
      .then(function () {
        lock.busy = false;
        lock.controller = null;
        lock.progress = null;
        var status = btn.nextElementSibling;
        if (status && status.classList.contains('operation-status')) status.remove();
        btn.removeAttribute('aria-busy');
        btn.replaceChildren();
        if (lead) btn.appendChild(lead);
        btn.appendChild(document.createTextNode(labelFn()));
        if (skel && skel.parentNode === output) output.replaceChildren.apply(output, prev);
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
  var ROUTE_LABELS = { grep: 'Tìm kiếm', squeeze: 'Nén & giải nén', logs: 'Phân tích log', images: 'Xử lý ảnh', tasks: 'Công việc' };

  // Remember the preference, not the resolved color, so system mode follows OS changes.
  (function setupTheme() {
    var preference = 'system';
    var media = window.matchMedia('(prefers-color-scheme: dark)');
    try { preference = localStorage.getItem('rust-toolkit-theme') || 'system'; } catch (_) {}
    if (['system', 'light', 'dark'].indexOf(preference) === -1) preference = 'system';
    var labels = { system: 'Theo hệ thống', light: 'Sáng', dark: 'Tối' };
    function applyTheme() {
      var dark = preference === 'dark' || (preference === 'system' && media.matches);
      document.documentElement.dataset.theme = dark ? 'dark' : 'light';
      $('theme-label').textContent = labels[preference];
      $('theme-symbol').textContent = preference === 'system' ? '◐' : dark ? '☾' : '☼';
      var next = ['system', 'light', 'dark'][(['system', 'light', 'dark'].indexOf(preference) + 1) % 3];
      $('theme-toggle').setAttribute('aria-label', 'Giao diện: ' + labels[preference] + '. Chuyển sang ' + labels[next].toLowerCase());
      $('theme-toggle').title = 'Chuyển chế độ màu: hệ thống → sáng → tối';
      document.querySelector('meta[name="theme-color"]').content = dark ? '#151b19' : '#f7f7f2';
    }
    $('theme-toggle').addEventListener('click', function () {
      preference = ['system', 'light', 'dark'][(['system', 'light', 'dark'].indexOf(preference) + 1) % 3];
      try { localStorage.setItem('rust-toolkit-theme', preference); } catch (_) {}
      applyTheme();
    });
    media.addEventListener('change', applyTheme);
    applyTheme();
  })();

  function setupGuidance() {
    var guides = {
      grep: { icon: 'target', title: 'Tìm đúng thứ bạn cần.', text: 'Kết quả sẽ xuất hiện ở đây, nhóm theo file và đánh dấu rõ từng đoạn khớp.', note: 'Đọc trực tiếp từ máy chạy server', tip: 'Một chút gợi ý', help: 'Tìm trong cả thư mục con, tự bỏ qua file nhị phân. Chỉ hiển thị tối đa 500 dòng kết quả đầu tiên.' },
      squeeze: { icon: 'files', title: 'Dung lượng nhỏ hơn. Dữ liệu như cũ.', text: 'Chọn một file bên cạnh để bắt đầu. Sau khi xử lý, bạn có thể xem dung lượng và tải kết quả về.', note: 'Đầu ra định dạng .huf, không phải .zip', tip: 'Nén hay giải nén?', help: 'File văn bản thường nén tốt hơn. Ảnh và video đã nén có thể không nhỏ hơn. Chỉ giải nén file .huf do công cụ này tạo ra.' },
      logs: { icon: 'database', title: 'Mỗi request, một góc nhìn.', text: 'Tải lên access log để xem biểu đồ theo giờ, mã HTTP và những IP, đường dẫn nổi bật.', note: 'Không thay đổi file log gốc', tip: 'Chọn đúng dữ liệu', help: 'Hỗ trợ access log Apache/Nginx dạng Common và Combined, không phải error log hay log ứng dụng tự do.' },
      images: { icon: 'files', title: 'Một thao tác. Cả bộ ảnh.', text: 'Chọn ảnh, thiết lập tùy chỉnh và xem trước kết quả. Từng ảnh có nút tải xuống riêng.', note: 'Xuất kết quả dưới dạng PNG', tip: 'Giữ đúng tỉ lệ', help: 'Chỉ nhập chiều rộng hoặc chiều cao để giữ tỉ lệ gốc. Các bước áp dụng: đổi kích thước → cắt → ảnh xám → chỉnh sáng.' }
    };
    Object.keys(guides).forEach(function (name) {
      var g = guides[name];
      var empty = el('div', { 'class': 'empty-state' },
        el('div', { 'class': 'empty-illustration', 'aria-hidden': 'true' }, icon(g.icon)),
        el('h3', { text: g.title }), el('p', { text: g.text })
      );
      if (name === 'grep') {
        var examples = el('div', { 'class': 'example-row' }, el('span', { text: 'Thử với' }));
        ['TODO|FIXME', 'fn main', 'error'].forEach(function (pattern) {
          examples.appendChild(el('button', { 'class': 'example-btn', type: 'button', text: pattern, onclick: function () {
            $('grep-pattern').value = pattern;
            $('grep-pattern').focus();
          } }));
        });
        empty.appendChild(examples);
      }
      empty.appendChild(el('span', { 'class': 'empty-footnote', text: g.note }));
      $(name + '-output').replaceChildren(empty);
      var region = $(name + '-output').parentNode;
      region.appendChild(el('aside', { 'class': 'tool-guide' }, el('strong', { text: g.tip }), document.createTextNode(g.help)));
    });
  }
  setupGuidance();

  function route() {
    var name = location.hash.replace(/^#/, '');
    if (ROUTES.indexOf(name) === -1) name = 'grep';
    $('current-tool').textContent = ROUTE_LABELS[name];
    document.title = ROUTE_LABELS[name] + ' · rust-toolkit';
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
    var lastResult = null;
    var lastPath = '';
    var indexPoll = null;

    function indexRoot() { return $('grep-path').value.trim() || '.'; }
    function updateIndexStatus(status) {
      $('grep-index-status').textContent = status.state + ' · ' + fmtNum(status.files) + ' file · ' + fmtBytes(status.indexed_bytes) + ' · ' + fmtNum(status.symbols) + ' ký hiệu · lần quét ' + fmtMs(status.last_scan_ms);
    }
    function pollIndex() {
      if (indexPoll) clearTimeout(indexPoll);
      apiJson('/api/index/status?root=' + encodeURIComponent(indexRoot())).then(function (data) {
        var status = data.status; updateIndexStatus(status);
        if (status.state === 'indexing') indexPoll = setTimeout(pollIndex, 1500);
        else if ($('grep-mode').value !== 'regex' && $('grep-pattern').value.trim()) {
          apiJson('/api/index/search', jsonBody('POST', { root: indexRoot(), query: $('grep-pattern').value, mode: $('grep-mode').value, limit: MAX_MATCHES }))
            .then(renderIndexed).catch(function () {});
        }
      }).catch(function () { $('grep-index-status').textContent = 'Chưa có chỉ mục. Nhấn “Tạo / cập nhật chỉ mục”.'; });
    }
    $('grep-index-build').addEventListener('click', function () {
      apiJson('/api/index/build', jsonBody('POST', { root: indexRoot() })).then(function (status) {
        updateIndexStatus(status); if (status.state === 'indexing') indexPoll = setTimeout(pollIndex, 1500);
      }).catch(function (err) { showError(errorLine, err.message); });
    });

    function renderIndexed(data) {
      var frag = document.createDocumentFragment();
      updateIndexStatus(data.status);
      if (data.status.state === 'indexing') indexPoll = setTimeout(pollIndex, 1500);
      frag.appendChild(el('p', { 'class': 'summary', text: fmtNum(data.hits.length) + ' kết quả · ' + data.mode + ' · chỉ mục thế hệ ' + fmtNum(data.status.generation) }));
      if (!data.hits.length) frag.appendChild(el('p', { 'class': 'empty', text: data.status.state === 'indexing' ? 'Đang lập chỉ mục nền, kết quả sẽ được cập nhật sau.' : 'Không tìm thấy kết quả phù hợp.' }));
      data.hits.forEach(function (hit) {
        var line = el('div', { 'class': 'line-row' }, el('span', { 'class': 'line-no', text: fmtPlain(hit.line) }), el('span', { 'class': 'line-text', text: hit.text }));
        var file = el('div', { 'class': 'card file-group' }, el('div', { 'class': 'file-header' },
          el('span', { 'class': 'file-name' }, icon('file-text'), el('span', { 'class': 'file-path', text: hit.path })),
          el('span', { 'class': 'badge', text: hit.kind ? hit.kind + ': ' + hit.symbol : 'điểm ' + hit.score })));
        file.appendChild(line);
        file.appendChild(el('div', { 'class': 'line-row grep-open-row' }, el('span', { 'class': 'line-no' }), el('a', {
          'class': 'link', href: vscodeUri(hit.path, hit.line), text: 'Mở trong VS Code'
        })));
        frag.appendChild(file);
      });
      output.replaceChildren(frag); reveal(output); setMeta('grep-meta', [data.status.root, fmtNum(data.status.files) + ' file trong chỉ mục']);
    }

    function csvCell(value) { return '"' + String(value == null ? '' : value).replace(/"/g, '""') + '"'; }
    function exportResults(kind) {
      if (!lastResult) return;
      var content;
      var type;
      var filename;
      if (kind === 'json') {
        content = JSON.stringify({ path: lastPath, query: $('grep-pattern').value, result: lastResult }, null, 2);
        type = 'application/json'; filename = 'search-results.json';
      } else {
        var rows = [['path', 'line', 'text']];
        (lastResult.matches || []).forEach(function (m) {
          rows.push([m.path, m.line, (m.segments || []).map(function (s) { return s.t; }).join('')]);
        });
        content = '\ufeff' + rows.map(function (row) { return row.map(csvCell).join(','); }).join('\r\n');
        type = 'text/csv;charset=utf-8'; filename = 'search-results.csv';
      }
      downloadBlob(new Blob([content], { type: type }), filename);
    }
    $('grep-export-json').addEventListener('click', function () { exportResults('json'); });
    $('grep-export-csv').addEventListener('click', function () { exportResults('csv'); });

    try {
      var savedSearch = JSON.parse(localStorage.getItem('rust-toolkit-search-prefs') || '{}');
      ['pattern', 'path', 'glob', 'exclude', 'before', 'after'].forEach(function (key) {
        var node = $('grep-' + key);
        if (node && savedSearch[key] != null) node.value = savedSearch[key];
      });
      ['ignore-case', 'invert', 'hidden'].forEach(function (key) {
        if (savedSearch[key] != null) $('grep-' + key).checked = savedSearch[key];
      });
    } catch (_) { /* ignore malformed local preferences */ }

    function render(data, path) {
      lastResult = data;
      lastPath = path;
      $('grep-export-json').disabled = false;
      $('grep-export-csv').disabled = false;
      var matches = Array.isArray(data.matches) ? data.matches : [];
      var errors = Array.isArray(data.errors) ? data.errors : [];
      var frag = document.createDocumentFragment();

      frag.appendChild(el('div', { 'class': 'stats' },
        statTile('target', 'Kết quả', { to: data.total_matches, fmt: fmtInt }),
        statTile('files', 'File khớp', { to: data.files_matched, fmt: fmtInt },
          'trên ' + fmtNum(data.files_scanned) + ' file'),
        statTile('clock', 'Thời gian', { to: data.elapsed_ms, fmt: fmtMs })
      ));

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
        var renderedLines = new Set();
        var group = el('div', { 'class': 'card file-group' },
          el('div', { 'class': 'file-header' },
            el('span', { 'class': 'file-name' }, icon('file-text'), el('span', { 'class': 'file-path', text: filePath })),
            el('span', { 'class': 'badge', text: fmtNum(rows.length) })
          )
        );
        rows.forEach(function (m) {
          (Array.isArray(m.before) ? m.before : []).forEach(function (context) {
            if (renderedLines.has(context.line)) return;
            renderedLines.add(context.line);
            group.appendChild(el('div', { 'class': 'line-row context-row' },
              el('span', { 'class': 'line-no', text: fmtPlain(context.line) }), el('span', { 'class': 'line-text', text: context.text })
            ));
          });
          var text = el('span', { 'class': 'line-text' });
          (Array.isArray(m.segments) ? m.segments : []).forEach(function (seg) {
            if (seg.m) text.appendChild(el('mark', { text: seg.t }));
            else text.appendChild(document.createTextNode(String(seg.t)));
          });
          group.appendChild(el('div', { 'class': 'line-row' },
            el('span', { 'class': 'line-no', text: fmtPlain(m.line) }),
            text
          ));
          var vscodeUrl = vscodeUri(m.path, m.line);
          group.appendChild(el('div', { 'class': 'line-row grep-open-row' }, el('span', { 'class': 'line-no' }), el('a', { 'class': 'link', href: vscodeUrl, text: 'Mở dòng ' + fmtPlain(m.line) + ' trong VS Code' })));
          renderedLines.add(m.line);
          (Array.isArray(m.after) ? m.after : []).forEach(function (context) {
            if (renderedLines.has(context.line)) return;
            renderedLines.add(context.line);
            group.appendChild(el('div', { 'class': 'line-row context-row' },
              el('span', { 'class': 'line-no', text: fmtPlain(context.line) }), el('span', { 'class': 'line-text', text: context.text })
            ));
          });
        });
        frag.appendChild(group);
      });

      output.replaceChildren(frag);
      reveal(output);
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
      var mode = $('grep-mode').value;
      var body = {
        pattern: pattern,
        path: path,
        ignore_case: $('grep-ignore-case').checked,
        invert: $('grep-invert').checked,
        hidden: $('grep-hidden').checked,
        max_matches: MAX_MATCHES,
        include_globs: $('grep-glob').value.split(',').map(function (x) { return x.trim(); }).filter(Boolean),
        exclude_globs: $('grep-exclude').value.split(',').map(function (x) { return x.trim(); }).filter(Boolean),
        context_before: Math.max(0, Math.min(5, Number($('grep-before').value) || 0)),
        context_after: Math.max(0, Math.min(5, Number($('grep-after').value) || 0))
      };
      try {
        localStorage.setItem('rust-toolkit-search-prefs', JSON.stringify({
          pattern: pattern, path: path, glob: $('grep-glob').value, exclude: $('grep-exclude').value,
          before: $('grep-before').value, after: $('grep-after').value,
          'ignore-case': $('grep-ignore-case').checked, invert: $('grep-invert').checked, hidden: $('grep-hidden').checked
        }));
      } catch (_) { /* search still works when storage is unavailable */ }
      runBusy(btn, lock, function () { return 'Tìm kiếm'; }, function (signal, onProgress) {
        clearError(errorLine);
        if (mode !== 'regex') {
          return apiUpload('/api/index/search', new Blob([JSON.stringify({ root: path, query: pattern, mode: mode, limit: MAX_MATCHES })], { type: 'application/json' }), signal, onProgress, 'json').then(
            function (res) { renderIndexed(res.response || {}); }, function (err) { showError(errorLine, err.message); });
        }
        var request = new Blob([JSON.stringify(body)], { type: 'application/json' });
        return apiUpload('/api/grep', request, signal, onProgress, 'json').then(
          function (res) { render(res.response || {}, path); },
          function (err) { showError(errorLine, err.message); }
        );
      }, output, true);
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
      var raw = res.getResponseHeader(name);
      var n = raw === null ? NaN : Number(raw);
      return isFinite(n) ? n : fallback;
    }

    /** Big figure: space saved "−39,6%" for compress (1 − out/in), expansion "×1,66" for decompress. */
    function bigFigure(r) {
      if (r.original <= 0) return '';
      if (r.mode === 'compress') {
        var saved = (1 - r.output / r.original) * 100;
        return (saved >= 0 ? '−' : '+') + fmtPct(Math.abs(saved));
      }
      return '×' + nf2.format(r.output / r.original);
    }

    function renderCard(r) {
      var big = bigFigure(r);
      var card = el('div', { 'class': 'card result-card lift' },
        el('div', { 'class': 'result-name', text: r.name }),
        big ? el('div', { 'class': 'result-big', text: big }) : null,
        el('div', {
          'class': 'result-sizes',
          text: fmtBytes(r.original) + ' → ' + fmtBytes(r.output) + ' · ' + fmtMs(r.elapsed)
        })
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
      var foot = el('div', { 'class': 'result-foot' });
      if (r.verified === 'true') {
        foot.appendChild(el('span', { 'class': 'verified' }, icon('check'), 'Giải nén lại khớp từng byte'));
      } else if (r.verified === 'false') {
        foot.appendChild(el('span', { 'class': 'verified is-bad', text: 'Giải nén lại không khớp' }));
      }
      foot.appendChild(el('a', { 'class': 'btn btn-primary', href: r.url, download: r.filename, title: r.filename },
        icon('download'), el('span', { 'class': 'btn-text', text: 'Tải ' + r.filename })));
      card.appendChild(foot);
      output.replaceChildren(card);
      reveal(output);
    }

    function pulse(node) {
      node.classList.remove('is-pulse');
      void node.offsetWidth; // restart the animation
      node.classList.add('is-pulse');
      setTimeout(function () { node.classList.remove('is-pulse'); }, 600);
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
      if (lock.busy) return;
      if (!file) {
        showError(errorLine, 'Chọn một file trước.');
        pulse(zone);
        return;
      }
      var f = file;
      runBusy(btn, lock, function () { return label; }, function (signal, onProgress) {
        clearError(errorLine);
        var url = '/api/squeeze/' + mode + '?name=' + encodeURIComponent(f.name);
        return apiUpload(url, f, signal, onProgress, 'blob')
          .then(function (res) {
            var out = { res: res, blob: res.response };
            var result = {
              mode: mode,
              name: f.name,
              original: headerNum(res, 'x-original-size', f.size),
              output: headerNum(res, 'x-output-size', out.blob.size),
              elapsed: headerNum(res, 'x-elapsed-ms', 0),
              verified: mode === 'compress' ? res.getResponseHeader('x-verified') : null,
              filename: parseFilename(res.getResponseHeader('content-disposition')) || fallbackName(mode, f.name),
              url: URL.createObjectURL(out.blob)
            };
            if (current) history.unshift(current);
            current = result;
            renderCard(result);
            renderHistory();
            PersistentHistory.add({ kind: 'squeeze', name: result.name, mode: result.mode, original: result.original,
              output: result.output, elapsed: result.elapsed, filename: result.filename, artifact: out.blob })
              .catch(function () { showError(errorLine, 'Kết quả đã tải được nhưng không thể lưu lịch sử trên thiết bị này.'); });
            setMeta('squeeze-meta', [result.name, fmtBytes(result.original), fmtMs(result.elapsed)]);
          })
          .catch(function (err) { showError(errorLine, err.message); });
      }, output, true);
    }

    setupDropzone(zone, input, function (files) {
      file = files[0];
      chosen.textContent = file.name + ' · ' + fmtBytes(file.size);
      clearError(errorLine);
    });

    btnCompress.addEventListener('click', function () { run('compress', btnCompress, 'Nén file'); });
    btnDecompress.addEventListener('click', function () { run('decompress', btnDecompress, 'Giải nén .huf'); });
    PersistentHistory.list('squeeze').then(function (items) {
      items.forEach(function (item) {
        var url = URL.createObjectURL(item.artifact);
        history.unshift(Object.assign({}, item, { url: url }));
      });
      renderHistory();
    }).catch(function () { /* optional local history */ });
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
    var baselineFile = null;
    var chartSeq = 0;
    var lastReport = null;

    function renderLogHistory(items) {
      var root = $('logs-history'); var list = $('logs-history-list');
      root.hidden = !items.length;
      var frag = document.createDocumentFragment();
      items.forEach(function (item) {
        var row = el('li', { 'class': 'history-item' }, el('span', { 'class': 'history-name', text: item.name }),
          el('span', { 'class': 'history-detail', text: new Date(item.created_at).toLocaleString('vi-VN') }));
        var restore = el('button', { type: 'button', 'class': 'link-button', text: 'Mở báo cáo' });
        restore.addEventListener('click', function () {
          if (item.comparison) {
            lastReport = item.report;
            output.replaceChildren(el('pre', { 'class': 'card report-json', text: JSON.stringify(item.report, null, 2) }));
            $('logs-export-json').disabled = false; $('logs-export-csv').disabled = false;
          } else render(item.report, item.name, false);
          if (item.config) {
            if (item.config.from != null) $('logs-from').value = item.config.from;
            if (item.config.to != null) $('logs-to').value = item.config.to;
            if (item.config.format) $('logs-format').value = item.config.format;
            if (item.config.top) $('logs-top').value = item.config.top;
          }
        });
        row.appendChild(restore); frag.appendChild(row);
      });
      list.replaceChildren(frag);
    }
    function refreshLogHistory() { PersistentHistory.list('logs').then(renderLogHistory).catch(function () { /* optional local history */ }); }

    function csvCell(value) { return '"' + String(value == null ? '' : value).replace(/"/g, '""') + '"'; }
    function exportReport(kind) {
      if (!lastReport) return;
      var content, mime, filename;
      if (kind === 'json') { content = JSON.stringify(lastReport, null, 2); mime = 'application/json'; filename = 'log-report.json'; }
      else {
        var r = lastReport.report || {};
        var rows = [['metric', 'value'], ['total_lines', r.total_lines], ['parsed', r.parsed], ['unparsed', r.unparsed], ['total_bytes', r.total_bytes]];
        (r.top_paths || []).forEach(function (x) { rows.push(['path:' + x.key, x.count]); });
        (r.top_ips || []).forEach(function (x) { rows.push(['ip:' + x.key, x.count]); });
        content = '\ufeff' + rows.map(function (row) { return row.map(csvCell).join(','); }).join('\r\n'); mime = 'text/csv;charset=utf-8'; filename = 'log-report.csv';
      }
      downloadBlob(new Blob([content], { type: mime }), filename);
    }
    $('logs-export-json').addEventListener('click', function () { exportReport('json'); });
    $('logs-export-csv').addEventListener('click', function () { exportReport('csv'); });
    $('logs-baseline').addEventListener('change', function () {
      baselineFile = this.files && this.files[0] || null;
      $('logs-compare').disabled = !baselineFile || !file;
    });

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

      var block = el('div', { 'class': 'card chart-block' },
        el('div', { 'class': 'card-head' },
          el('h2', { 'class': 'section-title', text: 'Request theo giờ' }),
          max > 0 ? el('span', { 'class': 'card-head-meta', text: 'cao nhất ' + peak.name }) : null
        )
      );
      // role=group (not img) so the focusable columns inside stay exposed to assistive tech.
      var chart = el('div', {
        'class': 'col-chart',
        role: 'group',
        'aria-label': 'Request theo giờ: tổng ' + fmtNum(total) + ' request' +
          (max > 0 ? ', cao nhất ' + peak.name + ' với ' + fmtNum(max) + ' request' : '')
      });
      var plot = el('div', { 'class': 'col-plot' });
      var labels = el('div', { 'class': 'col-labels', 'aria-hidden': 'true' });
      var tooltip = el('div', { 'class': 'tooltip', 'aria-hidden': 'true' });
      tooltip.hidden = true;

      buckets.forEach(function (b, i) {
        var bar = el('div', { 'class': 'col-bar' });
        bar.style.setProperty('--i', String(i));
        if (b.count > 0 && max > 0) {
          bar.style.height = (b.count / max) * 100 + '%';
          bar.style.minHeight = '1px';
        } else {
          bar.style.height = '0';
        }
        var col = el('div', {
          'class': 'col' + (max > 0 && b === peak ? ' is-peak' : ''),
          tabindex: '0',
          role: 'img',
          'aria-label': b.name + ', ' + fmtNum(b.count) + ' request'
        }, bar);
        function show() {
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
        }
        function hide() {
          col.classList.remove('is-active');
          tooltip.hidden = true;
        }
        col.addEventListener('pointerenter', show);
        col.addEventListener('pointerleave', function () {
          if (document.activeElement !== col) hide();
        });
        col.addEventListener('focus', show);
        col.addEventListener('blur', hide);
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
      rows.forEach(function (r, i) {
        var pct = total > 0 ? (r.count / total) * 100 : 0;
        var role = (r.key === '2xx' || r.key === '3xx' || r.key === '4xx' || r.key === '5xx') ? r.key : 'other';
        var fill = el('div', { 'class': 'status-fill role-' + role, style: { width: pct + '%' } });
        fill.style.setProperty('--i', String(i));
        list.appendChild(el('div', { 'class': 'status-row' },
          el('span', { 'class': 'status-label', text: r.key === 'other' ? 'Khác' : r.key }),
          el('div', { 'class': 'status-track', 'aria-hidden': 'true' }, fill),
          el('span', { 'class': 'status-value', text: fmtPct(pct) + ' · ' + fmtNum(r.count) })
        ));
      });
      return el('div', { 'class': 'card chart-block' },
        el('div', { 'class': 'card-head' }, el('h2', { 'class': 'section-title', text: 'Mã trạng thái' })),
        list
      );
    }

    function topTable(title, keyHeader, items, maxError) {
      items = Array.isArray(items) ? items : [];
      var block = el('div', { 'class': 'card' }, el('h2', { 'class': 'section-title', text: title }));
      var err = Number(maxError) || 0;
      if (err > 0) {
        // Server capped the distinct keys it tracks; counts may be slightly high.
        block.appendChild(el('p', { 'class': 'top-note', text: 'Ước lượng: log có quá nhiều giá trị khác nhau, mỗi số có thể cao hơn thực tế tối đa ' + fmtNum(err) + '.' }));
      }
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

    function render(data, name, persist) {
      lastReport = data;
      $('logs-export-json').disabled = false;
      $('logs-export-csv').disabled = false;
      var r = data.report || {};
      var frag = document.createDocumentFragment();
      var totalLines = Number(r.total_lines) || 0;
      var parsedPct = totalLines > 0 ? ((Number(r.parsed) || 0) / totalLines) * 100 : 0;
      frag.appendChild(el('div', { 'class': 'stats' },
        statTile('list', 'Tổng dòng', { to: totalLines, fmt: fmtInt }),
        statTile('circle-check', 'Đã phân tích', { to: parsedPct, fmt: fmtPct }, fmtNum(r.unparsed) + ' dòng lỗi'),
        statTile('database', 'Tổng dung lượng', { to: r.total_bytes, fmt: fmtBytes }),
        statTile('clock', 'Thời gian', { to: data.elapsed_ms, fmt: fmtMs },
          'TB ' + fmtBytes(r.average_bytes) + ' / request')
      ));
      frag.appendChild(hourChart(r.requests_per_hour));
      frag.appendChild(statusBars(r.status_classes));
      frag.appendChild(el('div', { 'class': 'top-grid' },
        topTable('Top đường dẫn', 'Đường dẫn', r.top_paths, r.top_paths_max_error),
        topTable('Top IP', 'IP', r.top_ips, r.top_ips_max_error),
        topTable('Top mã HTTP', 'Mã', r.top_status)
      ));
      output.replaceChildren(frag);
      reveal(output);
      setMeta('logs-meta', [name, fmtBytes(data.input_bytes), fmtMs(data.elapsed_ms)]);
      if (persist !== false) PersistentHistory.add({ kind: 'logs', name: name, report: data, config: { from: $('logs-from').value, to: $('logs-to').value,
        format: $('logs-format').value, top: $('logs-top').value } }).then(refreshLogHistory).catch(function () { /* report is still available for this session */ });
    }

    setupDropzone(zone, input, function (files) {
      file = files[0];
      chosen.textContent = file.name + ' · ' + fmtBytes(file.size);
      btn.disabled = false;
      $('logs-compare').disabled = !baselineFile;
      clearError(errorLine);
    });

    btn.addEventListener('click', function () {
      if (!file) return;
      var f = file;
      var url = '/api/logs/analyze?top=' + encodeURIComponent($('logs-top').value) +
        '&format=' + encodeURIComponent($('logs-format').value) +
        ($('logs-from').value ? '&from=' + encodeURIComponent($('logs-from').value) : '') +
        ($('logs-to').value ? '&to=' + encodeURIComponent($('logs-to').value) : '');
      runBusy(btn, lock, function () { return 'Phân tích'; }, function (signal, onProgress) {
        clearError(errorLine);
        return apiUpload(url, f, signal, onProgress, 'json').then(
          function (res) { render(res.response || {}, f.name); },
          function (err) { showError(errorLine, err.message); }
        );
      }, output, true);
    });

    $('logs-compare').addEventListener('click', function () {
      if (!file || !baselineFile) return;
      var fd = new FormData(); fd.append('baseline', baselineFile); fd.append('current', file);
      fd.append('format', $('logs-format').value); fd.append('top', $('logs-top').value);
      runBusy($('logs-compare'), lock, function () { return 'So sánh hai log'; }, function (signal, onProgress) {
        clearError(errorLine);
        return apiUpload('/api/logs/compare', fd, signal, onProgress, 'json').then(function (res) {
          var d = res.response || {};
          var frag = el('div', { 'class': 'card chart-block' },
            el('h2', { 'class': 'section-title', text: 'Chênh lệch giữa hai log' }),
            el('p', { text: 'Request: ' + fmtInt(d.request_delta) + ' · Dung lượng: ' + fmtBytes(d.bytes_delta) }),
            el('p', { text: 'Tỷ lệ lỗi: ' + fmtPct(d.baseline_error_rate) + ' → ' + fmtPct(d.current_error_rate) + ' (' + fmtNum(d.error_rate_delta_points) + ' điểm)' }));
          (d.alerts || []).forEach(function (message) { frag.appendChild(el('p', { 'class': 'error-line', text: message })); });
          (d.top_path_deltas || []).forEach(function (row) { frag.appendChild(el('p', { text: row.path + ': ' + fmtInt(row.baseline) + ' → ' + fmtInt(row.current) + ' (' + fmtInt(row.delta) + ')' })); });
          output.replaceChildren(frag); reveal(output);
          PersistentHistory.add({ kind: 'logs', name: baselineFile.name + ' ↔ ' + file.name, report: d, comparison: true })
            .then(refreshLogHistory).catch(function () { /* optional local history */ });
        }, function (err) { showError(errorLine, err.message); });
      }, output, true);
    });
    refreshLogHistory();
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
    var contrast = $('images-contrast');
    var contrastValue = $('images-contrast-value');
    var imageFormat = $('images-format');
    var imageQuality = $('images-quality');
    var imageQualityValue = $('images-quality-value');
    var previewUrls = [];
    var lock = { busy: false };
    var files = [];
    var imageHistory = [];
    var imageHistoryList = $('images-history-list');

    function renderImageHistory() {
      $('images-history').hidden = !imageHistory.length;
      var frag = document.createDocumentFragment();
      imageHistory.forEach(function (item) {
        var row = el('li', { 'class': 'history-item' },
          el('span', { 'class': 'history-name', text: item.name }),
          el('span', { 'class': 'history-detail', text: String(item.format || 'png').toUpperCase() + ' · ' + fmtPlain(item.out_w) + '×' + fmtPlain(item.out_h) }),
          el('a', { 'class': 'link', href: item.data_url, download: outName(item.name, item.format), text: 'Tải lại' }));
        var apply = el('button', { type: 'button', 'class': 'link-button', text: 'Dùng lại cấu hình' });
        apply.addEventListener('click', function () {
          Object.keys(item.config || {}).forEach(function (id) {
            var input = $(id); if (input) { if (input.type === 'checkbox') input.checked = !!item.config[id]; else input.value = item.config[id]; }
          });
          brightnessValue.textContent = fmtPlain(brightness.value); contrastValue.textContent = fmtPlain(contrast.value);
          imageQualityValue.textContent = fmtPlain(imageQuality.value); $('images-quality-field').hidden = imageFormat.value !== 'jpeg';
          rememberImagePrefs();
        });
        row.appendChild(apply); frag.appendChild(row);
      });
      imageHistoryList.replaceChildren(frag);
    }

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

    function outName(name, format) {
      var dot = name.lastIndexOf('.');
      var stem = dot > 0 ? name.slice(0, dot) : name;
      return stem + '_out.' + (format || 'png');
    }

    function card(r, originalFile) {
      var name = String(r.name);
      var c = el('div', { 'class': 'card image-card lift' });
      if (r.ok) {
        var preview = el('div', { 'class': 'image-preview image-compare' });
        var safe = typeof r.data_url === 'string' && r.data_url.indexOf('data:image/') === 0;
        if (safe && originalFile) {
          var originalUrl = URL.createObjectURL(originalFile);
          previewUrls.push(originalUrl);
          preview.appendChild(el('img', { 'class': 'compare-before', src: originalUrl, alt: 'Ảnh gốc: ' + name }));
          var processed = el('img', { 'class': 'compare-after', src: r.data_url, alt: 'Ảnh sau chỉnh sửa: ' + name });
          preview.appendChild(processed);
          preview.appendChild(el('span', { 'class': 'compare-label compare-label-before', text: 'Trước' }));
          preview.appendChild(el('span', { 'class': 'compare-label compare-label-after', text: 'Sau' }));
          var compare = el('input', { type: 'range', min: '0', max: '100', value: '50', 'class': 'compare-range', 'aria-label': 'So sánh ảnh trước và sau: ' + name });
          compare.addEventListener('input', function () { processed.style.clipPath = 'inset(0 0 0 ' + compare.value + '%)'; });
          c.appendChild(preview);
          c.appendChild(compare);
        } else {
          if (safe) preview.appendChild(el('img', { src: r.data_url, alt: name }));
          c.appendChild(preview);
        }
        c.appendChild(el('div', { 'class': 'image-name', text: name }));
        c.appendChild(el('div', {
          'class': 'image-detail',
          text: fmtPlain(r.in_w) + '×' + fmtPlain(r.in_h) + ' → ' + fmtPlain(r.out_w) + '×' + fmtPlain(r.out_h) +
            ' · ' + String(r.format || 'png').toUpperCase() + ' · ' + fmtBytes(r.out_bytes)
        }));
        if (r.quality) {
          var flags = [];
          if (r.quality.too_dark) flags.push('Có thể thiếu sáng');
          if (r.quality.likely_blurred) flags.push(r.quality.likely_shaken ? 'Có thể rung/mờ' : 'Có thể bị mờ');
          c.appendChild(el('div', { 'class': flags.length ? 'image-quality is-warning' : 'image-quality', text: flags.length ? flags.join(' · ') : 'Độ sáng và độ nét có vẻ ổn' }));
        }
        if (safe) {
          c.appendChild(el('a', { 'class': 'link', href: r.data_url, download: outName(name, r.format) },
            icon('download'), 'Tải xuống'));
        }
      } else {
        c.appendChild(el('div', { 'class': 'image-name', text: name }));
        c.appendChild(el('p', { 'class': 'image-error', text: r.error ? String(r.error) : 'Không xử lý được ảnh.' }));
      }
      return c;
    }

    function imageForm() {
      var fd = new FormData();
      var inputBytes = 0;
      files.forEach(function (f) { fd.append('files', f, f.name); inputBytes += f.size; });
      var width = $('images-width').value.trim();
      var height = $('images-height').value.trim();
      var crop = $('images-crop').value.trim();
      var bright = Number(brightness.value) || 0;
      var contrastDelta = Number(contrast.value) || 0;
      var rotate = $('images-rotate').value;
      if (width) fd.append('width', width);
      if (height) fd.append('height', height);
      if (crop) fd.append('crop', crop);
      if (bright !== 0) fd.append('brightness', String(bright));
      if (contrastDelta !== 0) fd.append('contrast', String(contrastDelta));
      if (rotate !== '0') fd.append('rotate', rotate);
      fd.append('output_format', imageFormat.value);
      fd.append('quality', imageQuality.value);
      if ($('images-grayscale').checked) fd.append('grayscale', 'true');
      if ($('images-sharpen').checked) fd.append('sharpen', 'true');
      if ($('images-denoise').checked) fd.append('denoise', 'true');
      if ($('images-white-balance').checked) fd.append('white_balance', 'true');
      fd.append('auto_orient', $('images-auto-orient').checked ? 'true' : 'false');
      if ($('images-keep-metadata').checked) fd.append('keep_metadata', 'true');
      if ($('images-flip-horizontal').checked) fd.append('flip_horizontal', 'true');
      if ($('images-flip-vertical').checked) fd.append('flip_vertical', 'true');
      return { form: fd, bytes: inputBytes };
    }

    function downloadArchive(button) {
      button.disabled = true;
      button.textContent = 'Đang tạo gói…';
      var controller = new AbortController();
      var cancel = el('button', { type: 'button', 'class': 'btn btn-secondary cancel-button', text: 'Hủy', onclick: function () { controller.abort(); } });
      button.after(cancel);
      apiUpload('/api/images/archive', imageForm().form, controller.signal, function (loaded, total) {
        if (loaded === null) button.textContent = 'Đang đóng gói ảnh…';
        else button.textContent = 'Đang tải lên ' + fmtPct(loaded / total * 100);
      }, 'blob').then(function (res) {
        var url = URL.createObjectURL(res.response);
        var link = el('a', { href: url, download: 'processed-images.zip' });
        document.body.appendChild(link); link.click(); link.remove();
        window.setTimeout(function () { URL.revokeObjectURL(url); }, 30000);
      }).catch(function (err) {
        if (err.name !== 'AbortError') showError(errorLine, err.message);
      }).then(function () { button.disabled = false; button.textContent = 'Tải tất cả dạng ZIP'; cancel.remove(); });
    }

    function render(data, inputBytes) {
      previewUrls.forEach(URL.revokeObjectURL);
      previewUrls = [];
      var results = Array.isArray(data.results) ? data.results : [];
      var frag = document.createDocumentFragment();
      var summary = el('div', { 'class': 'summary' },
        el('span', { 'class': 'summary-pill', text: fmtNum(results.length) + ' ảnh · song song' }),
        el('span', {
          text: fmtNum(data.ok) + ' thành công · ' + fmtNum(data.failed) + ' lỗi · ' + fmtMs(data.elapsed_ms)
        })
      );
      if (Number(data.ok) > 0) {
        summary.appendChild(el('button', { type: 'button', 'class': 'btn btn-secondary archive-button', text: 'Tải tất cả dạng ZIP', onclick: function (e) { downloadArchive(e.currentTarget); } }));
      }
      frag.appendChild(summary);
      var grid = el('div', { 'class': 'image-grid' });
      results.forEach(function (r, index) { grid.appendChild(card(r, files[index])); });
      var config = {};
      ['images-width', 'images-height', 'images-crop', 'images-brightness', 'images-contrast', 'images-rotate', 'images-format', 'images-quality', 'images-grayscale', 'images-sharpen', 'images-denoise', 'images-white-balance', 'images-auto-orient', 'images-keep-metadata', 'images-flip-horizontal', 'images-flip-vertical'].forEach(function (id) {
        var input = $(id); config[id] = input.type === 'checkbox' ? input.checked : input.value;
      });
      results.filter(function (r) { return r.ok && typeof r.data_url === 'string' && r.data_url.indexOf('data:image/') === 0; }).forEach(function (r) {
        var historyItem = { kind: 'images', name: r.name, format: r.format, out_w: r.out_w, out_h: r.out_h, data_url: r.data_url, config: config };
        imageHistory.unshift(historyItem);
        renderImageHistory();
        PersistentHistory.add(historyItem).then(function (items) {
          // Keep the just-completed item visible even if another tab finished a write concurrently.
          imageHistory = items; renderImageHistory();
        }).catch(function () { /* session history remains available */ });
      });
      frag.appendChild(grid);
      output.replaceChildren(frag);
      reveal(output);
      setMeta('images-meta', [fmtNum(results.length) + ' ảnh', fmtBytes(inputBytes), fmtMs(data.elapsed_ms)]);
    }

    setupDropzone(zone, input, function (list) {
      files = files.concat(list);
      clearError(errorLine);
      sync();
    });

    PersistentHistory.list('images').then(function (items) { imageHistory = items; renderImageHistory(); })
      .catch(function () { /* optional local history */ });

    brightness.addEventListener('input', function () {
      brightnessValue.textContent = fmtPlain(brightness.value);
      rememberImagePrefs();
    });
    contrast.addEventListener('input', function () {
      contrastValue.textContent = fmtPlain(contrast.value);
      rememberImagePrefs();
    });
    imageQuality.addEventListener('input', function () {
      imageQualityValue.textContent = fmtPlain(imageQuality.value);
      rememberImagePrefs();
    });
    imageFormat.addEventListener('change', function () {
      $('images-quality-field').hidden = imageFormat.value !== 'jpeg';
      $('images-keep-metadata').disabled = imageFormat.value !== 'jpeg';
      rememberImagePrefs();
    });
    function rememberImagePrefs() {
      try {
        var values = {};
        ['images-width', 'images-height', 'images-crop', 'images-brightness', 'images-contrast', 'images-rotate', 'images-format', 'images-quality', 'images-grayscale', 'images-sharpen', 'images-denoise', 'images-white-balance', 'images-auto-orient', 'images-keep-metadata', 'images-flip-horizontal', 'images-flip-vertical'].forEach(function (id) {
          var input = $(id);
          values[id] = input.type === 'checkbox' ? input.checked : input.value;
        });
        localStorage.setItem('rust-toolkit-images-prefs', JSON.stringify(values));
      } catch (_) { /* storage may be disabled */ }
    }
    try {
      var savedPrefs = JSON.parse(localStorage.getItem('rust-toolkit-images-prefs') || '{}');
      Object.keys(savedPrefs).forEach(function (id) {
        var input = $(id);
        if (input) {
          if (input.type === 'checkbox') input.checked = !!savedPrefs[id];
          else input.value = savedPrefs[id];
        }
      });
      brightnessValue.textContent = fmtPlain(brightness.value);
      contrastValue.textContent = fmtPlain(contrast.value);
      imageQualityValue.textContent = fmtPlain(imageQuality.value);
      $('images-quality-field').hidden = imageFormat.value !== 'jpeg';
      $('images-keep-metadata').disabled = imageFormat.value !== 'jpeg';
    } catch (_) { /* storage may be disabled */ }
    $('images-keep-metadata').disabled = imageFormat.value !== 'jpeg';
    ['images-width', 'images-height', 'images-crop', 'images-rotate', 'images-grayscale', 'images-sharpen', 'images-denoise', 'images-white-balance', 'images-auto-orient', 'images-keep-metadata', 'images-flip-horizontal', 'images-flip-vertical'].forEach(function (id) {
      $(id).addEventListener('change', rememberImagePrefs);
    });
    $('images-preset').addEventListener('change', function () {
      var presets = {
        document: { brightness: 12, contrast: 28, grayscale: true, sharpen: true, denoise: false, whiteBalance: true },
        lowlight: { brightness: 24, contrast: 14, grayscale: false, sharpen: true, denoise: true, whiteBalance: true },
        portrait: { brightness: 6, contrast: 12, grayscale: false, sharpen: false, denoise: true, whiteBalance: true }
      };
      var preset = presets[$('images-preset').value];
      if (!preset) return;
      brightness.value = preset.brightness;
      contrast.value = preset.contrast;
      $('images-grayscale').checked = preset.grayscale;
      $('images-sharpen').checked = preset.sharpen;
      $('images-denoise').checked = preset.denoise;
      $('images-white-balance').checked = preset.whiteBalance;
      brightnessValue.textContent = fmtPlain(brightness.value);
      contrastValue.textContent = fmtPlain(contrast.value);
      rememberImagePrefs();
    });

    btn.addEventListener('click', function () {
      if (!files.length) return;
      var request = imageForm();

      runBusy(btn, lock, buttonLabel, function (signal, onProgress) {
        clearError(errorLine);
        return apiUpload('/api/images/process', request.form, signal, onProgress, 'json').then(
          function (res) { render(res.response || {}, request.bytes); },
          function (err) { showError(errorLine, err.message); }
        );
      }, output, true);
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
      $('tasks-progress').hidden = !loaded || !tasks.length;
      $('tasks-progress-text').textContent = fmtNum(doneCount) + '/' + fmtNum(tasks.length) + ' xong';
      $('tasks-progress-fill').style.width = (tasks.length ? (doneCount / tasks.length) * 100 : 0) + '%';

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
