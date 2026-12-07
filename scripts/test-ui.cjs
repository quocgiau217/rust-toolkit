/* Browser smoke test for the dashboard; requires Playwright and Chrome.
 * Run against preview-ui.cjs and a disposable in-memory backend:
 *   node scripts/test-ui.cjs [http://127.0.0.1:4173]
 * Optional UI_SCREENSHOT_DIR saves desktop, mobile and dark screenshots.
 * All uploaded fixtures are generated in memory. Only this test's task is deleted. */
'use strict';
const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
const { chromium } = require('playwright');

const base = process.argv[2] || 'http://127.0.0.1:4173';
const routes = ['grep', 'squeeze', 'logs', 'images', 'tasks'];
const screenshotDir = process.env.UI_SCREENSHOT_DIR;
let checks = 0;
function check(condition, message) { assert.ok(condition, message); checks++; }

(async () => {
  const browser = await chromium.launch({ channel: 'chrome', headless: true });
  try {
    const context = await browser.newContext({ viewport: { width: 1440, height: 1000 }, colorScheme: 'light', reducedMotion: 'reduce' });
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    async function screenshot(name) {
      if (!screenshotDir) return;
      fs.mkdirSync(screenshotDir, { recursive: true });
      await page.screenshot({ path: path.join(screenshotDir, name + '.png'), fullPage: true });
    }
    async function go(route) {
      await page.locator(`.nav-item[data-route="${route}"]`).click();
      await page.locator(`#panel-${route}`).waitFor({ state: 'visible' });
      check(await page.locator('[data-panel]:visible').count() === 1, 'Only one tool is visible');
      check(await page.locator('.nav-item[aria-current="page"]').getAttribute('data-route') === route, 'Active navigation follows tool');
    }
    await page.goto(base);
    await page.locator('#grep-output .empty-state').waitFor();
    await screenshot('dashboard-desktop');

    // Actual interaction, not mocked responses.
    await page.locator('.example-btn').first().click();
    check(await page.locator('#grep-pattern').inputValue() === 'TODO|FIXME', 'Example fills the search field');
    await page.locator('#grep-pattern').fill('pub fn');
    await page.locator('#grep-path').fill('crates/minigrep/src/lib.rs');
    await page.locator('#grep-submit').click();
    await page.locator('#grep-output .file-group').first().waitFor();
    check(await page.locator('#grep-output mark').count() > 0, 'Search results highlight real matches');
    check(await page.locator('#grep-export-json').isEnabled(), 'Search report can be exported as JSON');
    check(await page.locator('#grep-export-csv').isEnabled(), 'Search matches can be exported as CSV');
    check(await page.locator('#grep-output a[href^="vscode://file/"]').count() > 0, 'Search results link to their editor line');
    check(await page.locator('#grep-submit').textContent() === 'Tìm kiếm', 'Search button label is restored');
    await screenshot('dashboard-results');
    await page.locator('#grep-pattern').fill('[');
    await page.locator('#grep-submit').click();
    await page.locator('#grep-error').waitFor({ state: 'visible' });
    check((await page.locator('#grep-error').textContent()).length > 0, 'Invalid regex reports an error');
    await page.locator('#grep-pattern').fill('pub fn find_spans');
    await page.locator('#grep-glob').fill('*.rs');
    await page.locator('#grep-before').fill('1');
    await page.locator('#grep-after').fill('1');
    await page.locator('#grep-submit').click();
    await page.locator('#grep-output .context-row').first().waitFor();
    const contextLines = await page.locator('#grep-output .line-no').allTextContents();
    check(new Set(contextLines).size === contextLines.length, 'Nearby matches render each source line only once');
    check(await page.locator('#grep-output .context-row').count() >= 1, 'Search shows requested surrounding lines');

    // Verify the cancellation control and cleanup even when a long response is pending.
    await page.route('**/api/grep', async route => {
      await new Promise(resolve => setTimeout(resolve, 1500));
      try { await route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ matches: [] }) }); } catch (_) {}
    });
    await page.locator('#grep-pattern').fill('cancel-me');
    await page.locator('#grep-submit').click();
    await page.locator('#panel-grep .cancel-button').waitFor({ state: 'visible' });
    await page.locator('#panel-grep .cancel-button').click();
    await page.locator('#grep-submit[aria-busy="true"]').waitFor({ state: 'detached' });
    check(await page.locator('#panel-grep .operation-status').count() === 0, 'Cancelling restores the idle search state');
    await page.unroute('**/api/grep');

    await page.locator('#grep-path').fill('crates/minigrep/src');
    await page.locator('#grep-pattern').fill('find_spans');
    await page.locator('#grep-mode').selectOption('symbols');
    await page.locator('#grep-index-build').click();
    await page.waitForFunction(() => document.querySelector('#grep-index-status')?.textContent.includes('ready'));
    await page.locator('#grep-submit').click();
    await page.locator('#grep-output .file-group').first().waitFor();
    check((await page.locator('#grep-output').textContent()).includes('find_spans'), 'Indexed symbol search finds Rust functions');
    await page.locator('#grep-mode').selectOption('regex');

    await go('squeeze');
    await page.locator('#squeeze-compress').click();
    await page.locator('#squeeze-error').waitFor({ state: 'visible' });
    const original = Buffer.from('Dashboard smoke test. Xin chào!\n'.repeat(200));
    await page.locator('#squeeze-file').setInputFiles({ name: 'ui-test.txt', mimeType: 'text/plain', buffer: original });
    await page.locator('#squeeze-compress').click();
    await page.locator('#squeeze-output .verified:not(.is-bad)').waitFor();
    const packed = Buffer.from(await page.locator('#squeeze-output a[download]').evaluate(async a => Array.from(new Uint8Array(await (await fetch(a.href)).arrayBuffer()))));
    check(packed.subarray(0, 4).toString() === 'HUF1', 'Compression produces the expected format');
    await page.locator('#squeeze-file').setInputFiles({ name: 'ui-test.txt.huf', mimeType: 'application/octet-stream', buffer: packed });
    await page.locator('#squeeze-decompress').click();
    await page.waitForFunction(() => document.querySelector('#squeeze-output a[download]')?.download === 'ui-test.txt');
    const restored = Buffer.from(await page.locator('#squeeze-output a[download]').evaluate(async a => Array.from(new Uint8Array(await (await fetch(a.href)).arrayBuffer()))));
    check(restored.equals(original), 'Decompression restores every byte');
    check(await page.locator('#squeeze-history-list li').count() === 1, 'Previous result remains in history');
    await page.reload();
    await page.locator('#squeeze-history-list li').first().waitFor();
    check(await page.locator('#squeeze-history-list li').count() >= 1, 'Compression history survives a page reload');

    await go('logs');
    const log = '127.0.0.1 - - [01/Dec/2026:14:00:00 +0700] "GET /home HTTP/1.1" 200 100\n127.0.0.2 - - [01/Dec/2026:15:00:00 +0700] "GET /missing HTTP/1.1" 404 20\n';
    await page.locator('#logs-file').setInputFiles({ name: 'access.log', mimeType: 'text/plain', buffer: Buffer.from(log) });
    await page.locator('#logs-from').fill('2026-12-01');
    await page.locator('#logs-to').fill('2026-12-01');
    await page.locator('#logs-submit').click();
    await page.locator('#logs-output .col-plot').waitFor();
    check(await page.locator('#logs-output .col[tabindex="0"]').count() >= 24, 'Log chart columns are keyboard accessible');
    await page.locator('#logs-output .table-toggle').click();
    check(await page.locator('#logs-output .hour-table-wrap').isVisible(), 'Log chart has a readable table view');
    check(await page.locator('#logs-export-json').isEnabled() && await page.locator('#logs-export-csv').isEnabled(), 'Log report exports are enabled after analysis');
    const baseline = '127.0.0.1 - - [01/Dec/2026:14:00:00 +0700] "GET /home HTTP/1.1" 200 100\n';
    await page.locator('#logs-baseline').setInputFiles({ name: 'baseline.log', mimeType: 'text/plain', buffer: Buffer.from(baseline) });
    await page.locator('.compare-logs summary').click();
    await page.locator('#logs-compare').click();
    await page.locator('#logs-output').getByText('Chênh lệch giữa hai log').waitFor();
    check((await page.locator('#logs-output').textContent()).includes('Tỷ lệ lỗi'), 'Log comparison shows error-rate changes');
    await screenshot('dashboard-logs');

    await go('images');
    const png = await page.evaluate(() => {
      const canvas = document.createElement('canvas'); canvas.width = 64; canvas.height = 32;
      const ctx = canvas.getContext('2d'); ctx.fillStyle = '#ad4b32'; ctx.fillRect(0, 0, 64, 32);
      return canvas.toDataURL('image/png').split(',')[1];
    });
    await page.locator('#images-file').setInputFiles({ name: 'sample.png', mimeType: 'image/png', buffer: Buffer.from(png, 'base64') });
    await page.locator('#images-width').fill('32');
    check(await page.locator('#images-sharpen').isVisible(), 'Image tool exposes mild sharpening');
    check(await page.locator('#images-denoise').isVisible(), 'Image tool exposes denoising');
    check(await page.locator('#images-white-balance').isVisible(), 'Image tool exposes automatic white balance');
    check(await page.locator('#images-auto-orient').isChecked(), 'EXIF orientation correction is enabled by default');
    check(await page.locator('#images-contrast').isVisible(), 'Image tool exposes contrast control');
    await page.locator('#images-contrast').fill('20');
    check(await page.locator('#images-rotate').isVisible(), 'Image tool exposes quarter-turn rotation');
    await page.locator('#images-rotate').selectOption('90');
    await page.locator('#images-format').selectOption('jpeg');
    await page.locator('#images-quality').fill('78');
    await page.locator('#images-flip-horizontal').check();
    await page.locator('#images-sharpen').check();
    await page.locator('#images-submit').click();
    await page.locator('#images-output .compare-after').waitFor();
    await page.waitForFunction(() => document.querySelector('#images-output .compare-after')?.naturalWidth === 16);
    check(await page.locator('#images-output .compare-after').evaluate(img => img.naturalHeight) === 32, 'Rotation applies after aspect-preserving resize');
    check(await page.locator('#images-output .compare-range').count() === 1, 'Image result includes an interactive before/after comparison');
    check(await page.locator('#images-output .image-quality').count() === 1, 'Image analysis reports blur and exposure hints');
    check(await page.locator('#images-output a[download]').count() === 1, 'Processed image can be downloaded');
    await page.locator('#images-output .archive-button').click();
    const archiveDownload = await page.waitForEvent('download');
    const archivePath = await archiveDownload.path();
    check((await fs.promises.readFile(archivePath)).subarray(0, 2).toString() === 'PK', 'Processed images download as a ZIP archive');
    await page.locator('#images-history-list li').first().waitFor();
    check(await page.locator('#images-history-list .link').count() >= 1, 'Processed images are saved for later download');

    await go('tasks');
    const title = `UI smoke test ${Date.now()}`;
    await page.locator('#tasks-input').fill(title);
    await page.locator('#tasks-input').press('Enter');
    const newTask = page.locator('.task-row').filter({ hasText: title });
    await newTask.waitFor();
    const taskId = await newTask.getAttribute('data-id');
    const task = page.locator(`.task-row[data-id="${taskId}"]`);
    await task.locator('input[type=checkbox]').check();
    await page.waitForFunction(t => Array.from(document.querySelectorAll('.task-row.is-done')).some(row => row.textContent.includes(t)), title);
    check(await page.locator('#tasks-progress').isVisible(), 'Task progress updates');
    await task.locator('.task-title').dblclick();
    await task.locator('.task-edit').fill(title + ' edited');
    await task.locator('.task-edit').press('Enter');
    await page.waitForFunction(t => Array.from(document.querySelectorAll('.task-title')).some(row => row.textContent === t + ' edited'), title);
    await task.locator('button[aria-label="Xóa"]').click();
    await task.waitFor({ state: 'detached' });
    check(await task.count() === 0, 'Create, complete, edit, delete task flow passes');

    // Theme persistence and following OS preference.
    await page.locator('#theme-toggle').click(); // system -> light
    await page.locator('#theme-toggle').click(); // light -> dark
    check(await page.locator('html').getAttribute('data-theme') === 'dark', 'Manual dark theme applies');
    await page.reload();
    check(await page.locator('html').getAttribute('data-theme') === 'dark', 'Theme survives reload');
    await go('grep');
    await screenshot('dashboard-dark');
    await page.locator('#theme-toggle').click(); // dark -> system
    await page.emulateMedia({ colorScheme: 'dark' });
    await page.waitForFunction(() => document.documentElement.dataset.theme === 'dark');
    await page.emulateMedia({ colorScheme: 'light' });
    await page.waitForFunction(() => document.documentElement.dataset.theme === 'light');
    check(true, 'System mode tracks OS appearance changes');

    // Real rendered layout checks across every tool and both themes.
    for (const colorScheme of ['light', 'dark']) {
      await page.emulateMedia({ colorScheme });
      for (const width of [320, 375, 768, 1024, 1440]) {
        await page.setViewportSize({ width, height: 900 });
        for (const route of routes) {
          await go(route);
          const size = await page.evaluate(() => ({ scroll: document.documentElement.scrollWidth, view: innerWidth }));
          check(size.scroll <= size.view, `${route} has no page overflow at ${width}px / ${colorScheme}: ${JSON.stringify(size)}`);
          check(await page.locator(`#panel-${route} .hero-title`).isVisible(), 'Tool title is visible');
        }
      }
    }
    await page.emulateMedia({ colorScheme: 'light' });
    await page.setViewportSize({ width: 375, height: 900 });
    await go('grep');
    await screenshot('dashboard-mobile');
    const brokenLabels = await page.locator('label[for]').evaluateAll(labels => labels.filter(label => !document.getElementById(label.htmlFor)).map(label => label.htmlFor));
    check(brokenLabels.length === 0, 'All labels point to existing controls');
    check(errors.length === 0, `No JavaScript errors: ${errors.join('; ')}`);
    console.log(`PASS: ${checks} dashboard checks, real API flows, 5 viewport sizes, both color themes.`);
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
