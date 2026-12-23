/**
 * Drives the built desktop app like a first-time user: tour, edit, undo,
 * export. Catches what type checks cannot, such as a CSP, capability, or IPC
 * mismatch that only shows in a release build.
 *
 *   npm run tauri build -- --no-bundle
 *   npm run smoke [-- path/to/bootanimix-studio.exe] [--screenshot file.png]
 *
 * Windows only: it talks to WebView2 over its remote debugging port.
 */
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const PORT = 9333;
const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: { screenshot: { type: 'string' } },
});
const exe =
  positionals[0] ??
  fileURLToPath(new URL('../src-tauri/target/release/bootanimix-studio.exe', import.meta.url));
assert.equal(process.platform, 'win32', 'the smoke test needs WebView2 on Windows');
assert.ok(existsSync(exe), `build the app first: ${exe} does not exist`);

// A fresh profile, so the app behaves as on its first launch.
const profile = mkdtempSync(join(tmpdir(), 'bootanimix-smoke-'));
const app = spawn(exe, {
  env: {
    ...process.env,
    WEBVIEW2_USER_DATA_FOLDER: profile,
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${PORT}`,
  },
});

async function until(what, probe, timeout = 20_000) {
  const deadline = Date.now() + timeout;
  for (;;) {
    const value = await probe().catch(() => null);
    if (value) return value;
    assert.ok(Date.now() < deadline, `timed out waiting for ${what}`);
    await sleep(100);
  }
}

const problems = [];
let socket;
let screenshot = async () => {};

async function connect() {
  const page = await until('the window', async () => {
    const targets = await (await fetch(`http://127.0.0.1:${PORT}/json`)).json();
    return targets.find((t) => t.type === 'page' && t.url.startsWith('http://tauri'));
  });
  socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    socket.onopen = resolve;
    socket.onerror = reject;
  });
  const pending = new Map();
  socket.onmessage = ({ data }) => {
    const { id, method, params, result } = JSON.parse(data);
    if (id) pending.get(id)?.(result);
    else if (method === 'Runtime.exceptionThrown') {
      problems.push(params.exceptionDetails.exception?.description);
    } else if (method === 'Log.entryAdded' && params.entry.level === 'error') {
      problems.push(params.entry.text);
    }
  };
  let last = 0;
  return (method, params = {}) =>
    new Promise((resolve) => {
      pending.set(++last, resolve);
      socket.send(JSON.stringify({ id: last, method, params }));
    });
}

try {
  const send = await connect();
  await send('Runtime.enable');
  await send('Log.enable');

  const evaluate = async (expression) => {
    const { result, exceptionDetails } = await send('Runtime.evaluate', {
      expression,
      awaitPromise: true,
      returnByValue: true,
    });
    assert.ok(!exceptionDetails, exceptionDetails?.exception?.description);
    return result.value;
  };
  const see = (text) =>
    until(`"${text}"`, () => evaluate(`document.body.innerText.includes(${JSON.stringify(text)})`));
  /** A real mouse click, so overlays that swallow input are noticed. */
  const click = async (label, scope = 'document') => {
    const find = `[...${scope}.querySelectorAll('button, [role=tab], label')].find((e) =>
      e.getClientRects().length &&
      (e.innerText.trim().startsWith(${JSON.stringify(label)}) || e.ariaLabel?.startsWith(${JSON.stringify(label)})))`;
    // Things slide into place, so wait until the target holds still.
    let before;
    const point = await until(`button "${label}"`, async () => {
      const now = await evaluate(`(() => { const r = ${find}.getBoundingClientRect();
        return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
      const steady = JSON.stringify(now) === before;
      before = JSON.stringify(now);
      return steady && now;
    });
    for (const type of ['mousePressed', 'mouseReleased']) {
      await send('Input.dispatchMouseEvent', { type, ...point, button: 'left', clickCount: 1 });
    }
    await sleep(150);
  };
  screenshot = async () => {
    if (!values.screenshot) return;
    const { data } = await send('Page.captureScreenshot', { format: 'png' });
    writeFileSync(values.screenshot, Buffer.from(data, 'base64'));
  };
  const step = (name) => console.log(`ok  ${name}`);

  await see('Give your phone a better first impression');
  step('welcome screen');

  const card = `document.querySelector('[aria-labelledby=tour-title]')`;
  await click('Take the two-minute tour');
  await see('This is the phone');
  await click('Next', card);
  await click('part1');
  await see("Nice, that's it.");
  await click('Next', card);
  await click('Finish boot now');
  await see("Nice, that's it.");
  for (let i = 0; i < 5; i += 1) await click('Next', card);
  await click('Start creating');
  step('guided tour');

  const painted = `(() => { const c = document.querySelector('.device canvas');
    const { data } = c.getContext('2d').getImageData(0, 0, c.width, c.height);
    return data.some((v, i) => i % 4 < 3 && v > 60); })()`;
  await click('Play');
  await until('a visible frame in the preview', () => evaluate(painted));
  step('preview shows real frames');
  await sleep(700);
  await screenshot();

  await click('Add part');
  await see('1 problem to fix');
  await click('Undo: Add');
  await see('Ready to export');
  step('edit, check, undo');

  // Focus stays in a field after changing it. Undo has to work from there.
  const press = async (key, modifiers = 0) => {
    const code = /^[a-z]$/.test(key) ? `Key${key.toUpperCase()}` : key;
    const windowsVirtualKeyCode = { Tab: 9, Backspace: 8 }[key] ?? key.toUpperCase().charCodeAt(0);
    const event = { key, code, modifiers, windowsVirtualKeyCode };
    const text = modifiers || key.length > 1 ? {} : { text: key };
    await send('Input.dispatchKeyEvent', { type: text.text ? 'keyDown' : 'rawKeyDown', ...event, ...text });
    await send('Input.dispatchKeyEvent', { type: 'keyUp', ...event });
    await sleep(150);
  };
  const [CTRL, CTRL_SHIFT] = [2, 10];
  const field = (label) => `[...document.querySelectorAll('label')]
    .find((e) => e.innerText.trim() === ${JSON.stringify(label)}).control`;
  /** The field, and the project behind it: after an undo there is something to redo. */
  const shows = async (label, value, next) => {
    const button = next === 'redo' ? 'Redo: ' : 'Undo: ';
    await until(`${label} to be ${value}`, () => evaluate(`${field(label)}.value === '${value}'`), 5000);
    await until(`"${button}"`, () => evaluate(`!!document.querySelector('[aria-label^="${button}"]')`), 5000);
  };

  await click('Animation');
  const fps = await evaluate(`${field('Speed')}.value`);
  await evaluate(`${field('Speed')}.select()`);
  for (const key of ['2', '4']) await press(key);
  await press('z', CTRL);
  assert.notEqual(await evaluate(`${field('Speed')}.value`), '24', 'undo typing');
  await press('y', CTRL);
  await until('the typing to return', () => evaluate(`${field('Speed')}.value === '24'`), 5000);
  await press('Tab'); // Stores 24. Focus moves on to the next control.
  await shows('Speed', '24', 'undo');
  await evaluate(`${field('Width')}.focus()`);
  for (const [redo, modifiers] of [['y', CTRL], ['z', CTRL_SHIFT]]) {
    await press('z', CTRL);
    await shows('Speed', fps, 'redo');
    await press(redo, modifiers);
    await shows('Speed', '24', 'undo');
  }
  await press('z', CTRL);
  await shows('Speed', fps, 'redo');

  await click('Part');
  const repeat = await evaluate(`${field('Repeat')}.value`);
  const other = repeat === 'finite' ? 'infinite' : 'finite';
  await evaluate(`(() => { const s = ${field('Repeat')}; s.focus(); s.value = '${other}';
    s.dispatchEvent(new Event('change', { bubbles: true })); })()`);
  await shows('Repeat', other, 'undo');
  await press('z', CTRL);
  await shows('Repeat', repeat, 'redo');
  await press('y', CTRL);
  await shows('Repeat', other, 'undo');
  await press('z', CTRL);
  await shows('Repeat', repeat, 'redo');
  step('undo and redo from inside a field');

  for (const kind of ['Magisk module', 'Samsung module', 'bootanimation.zip']) {
    await click('Export');
    await click(kind, `document.querySelector('dialog')`);
    if (kind === 'Samsung module') await see("Left out: 'part2'");
    await click('Export', `document.querySelector('dialog footer')`);
    await see('Export finished');
    await click('Done');
  }
  step('export');

  assert.deepEqual(problems, [], 'the app logged errors');
  step('no errors logged');
} catch (error) {
  await screenshot();
  throw error;
} finally {
  socket?.close();
  app.kill();
  await sleep(1000);
  try {
    rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 });
  } catch {
    console.warn(`could not remove ${profile}`);
  }
}
