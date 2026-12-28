// The sanitizer needs a real HTML parser, so these run in a headless Chromium when one is
// installed (CHROME_BIN overrides the search) and are skipped otherwise.
import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';
import { build } from 'esbuild';

function findChromium() {
  if (process.env.CHROME_BIN) return process.env.CHROME_BIN;
  const cloak = join(homedir(), '.cloakbrowser');
  const found = existsSync(cloak)
    ? readdirSync(cloak).map((dir) => join(cloak, dir, 'chrome')).filter(existsSync)
    : [];
  found.push('/usr/bin/chromium', '/usr/bin/chromium-browser');
  if (process.env.CI) found.push('/usr/bin/google-chrome');
  return found.find(existsSync);
}

const chromium = findChromium();

const ADVERSARIAL = [
  '<img src="x" onerror="window.PWN=1">',
  '<a href="javascript:window.PWN=1">js</a><a href="  JaVaScRiPt:alert(1)">js</a>',
  '<a href="&#106;avascript:alert(1)">entity</a><a href="javascript&colon;alert(1)">colon</a><a href="jav&#x09;ascript:alert(1)">tab</a>',
  '<a href="data:text/html,<script>1</script>">data</a><img src="data:image/svg+xml;base64,PHN2Zy8+">',
  '<svg><image href="https://t.example/x.gif"/><script>window.PWN=1</script></svg>',
  '<math><mtext><table><mglyph><style><img src=x onerror=window.PWN=1>',
  '<svg></p><style><a id="</style><img src=1 onerror=window.PWN=1>">',
  '<form><math><mtext></form><form><mglyph><style></math><img src onerror=window.PWN=1>',
  '<noscript><p title="</noscript><img src=x onerror=window.PWN=1>">',
  '<math><annotation-xml encoding="text/html"><img src=x onerror=window.PWN=1></annotation-xml></math>',
  '<svg><foreignObject><iframe srcdoc="<script>parent.PWN=1</script>"></iframe></foreignObject></svg>',
  '<template><img src=x onerror=window.PWN=1></template><xmp><img src=x onerror=window.PWN=1></xmp>',
  '<plaintext><img src=x onerror=window.PWN=1>',
  '<table><caption><table><tr><td><svg onload=window.PWN=1></td></tr></table></caption></table>',
  '<table background="javascript:alert(1)" style="width:expression(alert(1))" onclick="window.PWN=1"><tr><td style="background:url(javascript:alert(1))">x</td></tr></table>',
  '<object><img src=x onerror=window.PWN=1></object><noembed><img src=x onerror=window.PWN=1></noembed>',
  '<xlink:a xmlns:xlink=x href="javascript:1">q</xlink:a><x-foo><b onmouseover=window.PWN=1>nest</b></x-foo>',
];

// Controls named after DOM properties, which once hid a form's content from the walk.
const CLOBBER_BODY =
  '<img src="https://evil.test/track.gif" onerror="window.PWN=1"><a href="javascript:window.PWN=1">x</a>' +
  '<meta http-equiv="refresh" content="0;url=https://evil.test/refresh"><link rel="preconnect" href="https://evil.test">' +
  '<link rel="stylesheet" href="https://evil.test/css"><div style="background:url(https://evil.test/bg)">kept</div>';
const CLOBBER = [
  ...['input name="childNodes"', 'input name="attributes"', 'fieldset name="childNodes"', 'output name="childNodes"',
    'img name="childNodes"', 'img id="childNodes"', 'object name="childNodes"', 'input name="tagName"', 'button name="removeAttribute"']
    .flatMap((control) => [
      `<form id="f">${CLOBBER_BODY}</form><${control} form="f">`,
      `<form>${CLOBBER_BODY}<${control}></form>`,
    ]),
  `<img name="body"><img name="querySelectorAll"><form name="createTreeWalker">${CLOBBER_BODY}<input name="querySelectorAll"></form>`,
  `<table><form id="t"><tr><td>${CLOBBER_BODY}<input name="childNodes"></td></tr></form></table>`,
  `<div><form id="n">${CLOBBER_BODY}<template><input form="n" name="childNodes"></template><svg><input form="n" name="childNodes"></svg>` +
    '<math><mi name="childNodes"></mi></math><noscript><input name="childNodes"></noscript><input form="n" name="childNodes"></form></div>',
  `<form id="f" name="attributes" style="background:url(https://evil.test/formbg)" action="https://evil.test/post">${CLOBBER_BODY}</form><input form="f" name="attributes">`,
];

const CASES = `
const bad = (html) => {
  const box = document.createElement('div');
  box.innerHTML = html;
  return [...box.querySelectorAll('*')].filter((el) =>
    /^(script|iframe|svg|math|object|embed|style|form|template)$/i.test(el.localName) ||
    [...el.attributes].some((a) => a.name.startsWith('on') ||
      /^(href|src|background|action)$/.test(a.name) && /^\\s*(javascript|vbscript|data:text)/i.test(a.value) ||
      a.name === 'style' && /expression\\(|javascript:/i.test(a.value))
  ).map((el) => el.outerHTML);
};
const table = '<table width="400"><caption>Invoice</caption><colgroup><col span="1" width="200"></colgroup>' +
  '<thead><tr><th>Item</th></tr></thead><tbody><tr><td colspan="2" rowspan="1" align="right" valign="top">Widget</td></tr></tbody><tfoot><tr><td>Total</td></tr></tfoot></table>';
const quoted = lib.sanitizeComposeHtml('<p><img src="https://t.example/p.gif"></p>', true);
const link = lib.sanitizeIncoming('<a href="https://evil.example/x" title="https://bank.example">bank.example</a>');
const broken = ['http://', 'https:', 'https://%%unsubscribe%%', 'http://['].map((href) =>
  lib.sanitizeIncoming('<p>before <a href="' + href + '" title="fake">link</a> after</p>'));
const escaped = (html) => {
  const box = document.createElement('template');
  box.innerHTML = html;
  return [...box.content.querySelectorAll('*')].filter((el) =>
    /^(script|iframe|meta|link|form|input|object|fieldset|output|button|base|svg|math)$/i.test(el.localName) ||
    [...el.attributes].some((a) => a.name.startsWith('on') || ['name', 'id', 'form', 'background', 'action'].includes(a.name) ||
      a.name === 'href' && /^javascript:/i.test(a.value) || /^(src|style)$/.test(a.name) && /evil\\.test/.test(a.value))
  ).map((el) => el.outerHTML);
};
document.body.textContent = JSON.stringify({
  clobber: CLOBBERING.map((payload) => {
    const once = lib.sanitizeComposeHtml(payload, true);
    const shown = lib.sanitizeIncomingBlocked(payload);
    return {
      compose: escaped(once), signature: escaped(lib.signature(payload).replace(/ src="https:[^"]*"/g, "")), incoming: escaped(shown),
      stable: lib.sanitizeComposeHtml(once, true) === once,
      restored: escaped(lib.restoreRemoteImages(once).replace(/ src="https:[^"]*"/g, '')),
    };
  }),
  nested: (() => {
    const draft = '<p><br></p><div data-shuttle-signature=""><div>Sam</div><div>Example Ltd</div></div>';
    return { only: lib.isOnlyGenerated(draft), written: lib.isOnlyGenerated(draft + '<p>hello</p>'), preview: lib.emailDraftPreview('<p>hi</p>' + draft + '<p>after</p>') };
  })(),
  adversarial: PAYLOADS.map((payload) => {
    const once = lib.sanitizeComposeHtml(payload);
    return { bad: bad(once), badTwice: bad(lib.sanitizeComposeHtml(once)) };
  }),
  table: lib.sanitizeComposeHtml(table),
  quoted,
  broken,
  restored: lib.restoreRemoteImages(quoted),
  restoredAgain: lib.sanitizeComposeHtml(quoted, true),
  form: lib.sanitizeIncoming('<form action="https://x.example"><p>Body in a form</p><input name="a"></form>'),
  relative: lib.build('<base href="https://cdn.example/mail/"><img src="logo.png">', true),
  noBase: lib.build('<img src="/logo.png">', true),
  link,
});
`;

test('email HTML sanitizer', { skip: chromium ? false : 'no Chromium installed' }, async (t) => {
  const bundle = await build({
    stdin: {
      contents: `import * as eh from './src/lib/emailHtml.ts';
        import { isOnlyGenerated, signatureBlock } from './src/lib/email.ts';
        window.lib = { ...eh, isOnlyGenerated, signature: signatureBlock,
          sanitizeIncomingBlocked: (html) => new DOMParser().parseFromString(eh.buildEmailDocument(html, true).html, 'text/html').body.innerHTML,
          build: eh.buildEmailDocument,
          sanitizeIncoming: (html) => new DOMParser().parseFromString(eh.buildEmailDocument(html).html, 'text/html').body.innerHTML,
        };`,
      resolveDir: process.cwd(),
    },
    bundle: true,
    format: 'iife',
    write: false,
  });
  const script = (code) => `<script>${code.replaceAll('</script', '<\\/script').replaceAll('<!--', '<\\!--')}</script>`;
  const dir = mkdtempSync(join(tmpdir(), 'shuttle-sanitizer-'));
  let result;
  try {
    const page = join(dir, 'page.html');
    writeFileSync(page, '<!doctype html><meta charset="utf-8"><body>' + script(bundle.outputFiles[0].text) +
      script(`const PAYLOADS = ${JSON.stringify(ADVERSARIAL)};const CLOBBERING = ${JSON.stringify(CLOBBER)};${CASES}`));
    const dom = execFileSync(chromium, [
      '--headless', '--disable-gpu', '--no-sandbox', `--user-data-dir=${join(dir, 'profile')}`,
      '--host-resolver-rules=MAP * ~NOTFOUND', '--dump-dom', `file://${page}`,
    ], { encoding: 'utf8', timeout: 60_000, stdio: ['ignore', 'pipe', 'ignore'] });
    const json = /<body>(\{[\s\S]*\})<\/body>/.exec(dom)?.[1];
    assert.ok(json, 'the page produced a result');
    result = JSON.parse(json.replaceAll('&lt;', '<').replaceAll('&gt;', '>').replaceAll('&nbsp;', '\u00a0').replaceAll('&amp;', '&'));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }

  await t.test('no payload leaves anything that can run', () => {
    result.adversarial.forEach((r, i) => assert.deepEqual(r, { bad: [], badTwice: [] }, ADVERSARIAL[i]));
  });
  await t.test('a control named after a DOM property hides nothing', () => {
    result.clobber.forEach((r, i) =>
      assert.deepEqual(r, { compose: [], signature: [], incoming: [], stable: true, restored: [] }, CLOBBER[i]));
  });
  await t.test('a signature of nested blocks is removed whole', () => {
    assert.deepEqual(result.nested, { only: true, written: false, preview: 'hi after' });
  });
  await t.test('tables survive quoting', () => {
    for (const piece of ['<table width="400">', '<caption>', '<col ', '<thead>', '<tfoot>', 'colspan="2"', 'align="right"', 'valign="top"']) {
      assert.ok(result.table.includes(piece), `${piece} in ${result.table}`);
    }
  });
  await t.test('quoted remote images stay inert until the mail is sent', () => {
    assert.doesNotMatch(result.quoted, /[\s"]src="https:/);
    assert.match(result.quoted, /data-shuttle-src="https:\/\/t\.example\/p\.gif"/);
    assert.match(result.restored, / src="https:\/\/t\.example\/p\.gif"/);
    assert.doesNotMatch(result.restored, /data-shuttle-src/);
    assert.equal(result.restoredAgain, result.quoted);
  });
  await t.test('a mail wrapped in a form keeps its text', () => {
    assert.match(result.form, /Body in a form/);
    assert.doesNotMatch(result.form, /<form|<input/);
  });
  await t.test('relative images are missing, never guessed from the sender', () => {
    assert.equal(result.noBase.blocked, false);
    assert.match(result.noBase.html, /data-cid-missing/);
    assert.doesNotMatch(result.noBase.html, /logo\.png/);
    assert.equal(result.relative.blocked, true);
  });
  await t.test('a malformed link does not stop the mail from showing', () => {
    for (const html of result.broken) {
      assert.match(html, /before .*link.* after/);
      assert.doesNotMatch(html, /href=|fake/);
    }
  });
  await t.test('a link tooltip shows the real destination', () => {
    assert.match(result.link, /title="https:\/\/evil\.example\/x"/);
  });
});
