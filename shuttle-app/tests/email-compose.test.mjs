import test from 'node:test';
import assert from 'node:assert/strict';
import { build } from 'esbuild';

async function load(entry) {
  const result = await build({ entryPoints: [entry], bundle: true, platform: 'node', format: 'esm', write: false });
  return import(`data:text/javascript;base64,${Buffer.from(result.outputFiles[0].text).toString('base64')}`);
}

const drafts = await load('src/lib/composeDrafts.ts');
const saver = await load('src/lib/providerDrafts.ts');
const { createOutbox } = await load('src/lib/outbox.ts');
const email = await load('src/lib/email.ts');

const tick = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms));

function storage(initial = null) {
  const state = { sealed: initial, fail: false, cleared: false, notices: [] };
  return {
    state,
    load: async () => state.sealed,
    save: async (json) => {
      if (state.fail) throw new Error('disk full');
      state.sealed = json;
    },
    legacy: () => (state.cleared ? { drafts: {}, subjects: {} } : { drafts: { old: '<p>old</p>' }, subjects: { old: 'Hello' } }),
    clearLegacy: () => (state.cleared = true),
    onNotice: (message) => state.notices.push(message),
    delay: 1,
  };
}

test('a draft comes back after a restart with its reply target, subject and recipients', async () => {
  const backing = storage();
  const first = drafts.createDraftStore(backing);
  await first.load();
  first.set('c1', {
    body: '<p>hi</p>', subject: 'Re: x', replyTo: { id: 'm1' }, replyAll: true,
    fields: { to: [{ name: 'Ana', email: 'a@example.com' }], cc: [], bcc: [], toText: '', ccText: '', bccText: '' },
    forward: { source: { id: 'm2' }, skip: [1] },
  });
  await first.flush();
  const second = drafts.createDraftStore(backing);
  await second.load();
  assert.deepEqual(second.get('c1'), { ...first.get('c1'), discarded: false });
});

test('localStorage drafts are removed only after a save succeeded', async () => {
  const backing = storage();
  backing.state.fail = true;
  const store = drafts.createDraftStore(backing);
  await store.load();
  assert.equal(backing.state.cleared, false);
  assert.match(backing.state.notices.at(-1), /could not be saved/);
  backing.state.fail = false;
  await store.flush();
  assert.equal(backing.state.cleared, true);
  assert.equal(backing.state.notices.at(-1), null);
  assert.equal(JSON.parse(backing.state.sealed).drafts.old.subject, 'Hello');
});

test('one oversized draft does not stop the others being saved', async () => {
  const backing = storage();
  const store = drafts.createDraftStore(backing);
  await store.load();
  store.set('huge', { body: 'x'.repeat(drafts.MAX_DRAFT_BYTES) });
  store.set('small', { body: 'keep me' });
  await store.flush();
  const saved = JSON.parse(backing.state.sealed).drafts;
  assert.equal(saved.small.body, 'keep me');
  assert.equal(saved.huge, undefined);
  assert.match(backing.state.notices.at(-1), /too large/);
});

test('a mail in flight at quit comes back as uncertain, and removed accounts are pruned', async () => {
  const backing = storage(JSON.stringify({ version: 1, drafts: {
    a: { body: 'b', sending: true, account_id: 'kept' },
    z: { body: 'b', account_id: 'gone' },
  } }));
  const store = drafts.createDraftStore(backing);
  await store.load();
  assert.equal(store.get('a').uncertain, true);
  assert.equal(store.get('a').sending, false);
  store.prune(['kept']);
  assert.equal(store.get('z'), undefined);
  assert.ok(store.get('a'));
});

const job = (attachmentKey, attachments) => ({
  accountId: 'a', conversationId: 'c', attachmentKey,
  build: () => ({ subject: 's', attachments }),
});

test('autosave leaves unchanged attachments out and resends them when asked', async () => {
  const sent = [];
  let needed = false;
  const s = saver.createProviderSaver({
    save: async (_a, _c, payload) => {
      sent.push(payload.attachments);
      if (needed && payload.attachments === null) throw new Error('attachments_needed: gone');
    },
    remove: async () => {},
  });
  const files = [{ data_base64: 'AAAA' }];
  for (let i = 0; i < 3; i++) {
    needed = i === 2;
    s.schedule(job('k', files), 0);
    await tick(5);
  }
  assert.deepEqual(sent, [files, null, null, files]);
});

test('large attachments wait longer', () => {
  assert.equal(saver.providerDraftDelay([]), 1400);
  assert.equal(saver.providerDraftDelay([{ data_base64: 'x'.repeat(2 * 1024 * 1024) }]), 15000);
});

test('cancel waits for a running save and drops the queued one', async () => {
  let release;
  const saved = [];
  const s = saver.createProviderSaver({
    save: async (_a, _c, payload) => {
      saved.push(payload.subject);
      await new Promise((resolve) => (release = resolve));
    },
    remove: async () => {},
  });
  const named = (subject) => ({ ...job('k', []), build: () => ({ subject }) });
  s.schedule(named('one'), 0);
  await tick(5);
  s.schedule(named('two'), 0);
  await tick(5);
  s.schedule(named('three'), 50);
  let cancelled = false;
  const done = s.cancel('c').then(() => (cancelled = true));
  await tick(5);
  assert.equal(cancelled, false);
  release();
  await done;
  await tick(70);
  assert.deepEqual(saved, ['one']);
});

test('undo takes a held mail back; otherwise it is sent once', async () => {
  const outbox = createOutbox(() => {});
  let sends = 0;
  const send = async () => void sends++;
  const held = outbox.submit('c', 1, send);
  assert.equal(outbox.undo('c'), true);
  assert.equal(await held, false);
  assert.equal(sends, 0);
  const going = outbox.submit('c', 0.01, send);
  assert.equal(await outbox.submit('c', 0, send), false);
  assert.equal(await going, true);
  assert.equal(sends, 1);
  await assert.rejects(outbox.submit('c', 0, async () => { throw new Error('nope'); }));
  assert.equal(outbox.busy('c'), false);
});

test('attachment names cannot be disguised, and risky ones are recognised', () => {
  assert.equal(email.cleanFileName('photo\u202Egpj.exe'), 'photogpj.exe');
  for (const name of ['a.exe', 'a.HTML', 'a.svg', 'a.docm', 'a.sh', 'invoice.pdf.exe', 'invoice.pdf.zzz', 'x\u202Efdp.txt', 'run.js. ']) {
    assert.equal(email.isRiskyAttachment(name), true, name);
  }
  for (const name of ['report.pdf', 'photo.jpg', 'notes.txt', 'data.tar.gz', 'sheet.xlsx', 'file.pdf.sig']) {
    assert.equal(email.isRiskyAttachment(name), false, name);
  }
});

test('a link whose text names another host is questioned', () => {
  assert.equal(email.linkMismatch('bank.example.com', 'https://evil.example.net/x'), 'evil.example.net');
  assert.equal(email.linkMismatch('https://example.com/login', 'https://example.com.evil.test/'), 'example.com.evil.test');
  assert.equal(email.linkMismatch('ana@bank.example', 'mailto:ana@evil.example'), 'evil.example');
  assert.equal(email.linkMismatch('аpple.com', 'https://xn--pple-43d.com/'), 'xn--pple-43d.com');
  assert.equal(email.linkMismatch('example.com', 'https://www.example.com/a'), null);
  assert.equal(email.linkMismatch('the docs', 'https://evil.example.net/'), null);
  assert.equal(email.linkMismatch('report.pdf', 'https://files.example.net/r'), null);
});

const mail = (metadata) => ({ id: 'm', conversation_id: 'c', direction: 'inbound', body: '', timestamp: '2026-12-01T10:00:00Z',
  metadata: { email_from: [{ name: 'Ana', email: 'Ana@Example.com' }], ...metadata } });

test('always-show-images is not honoured for a sender that failed DMARC or spoofs you', () => {
  const senders = ['ana@example.com'];
  assert.equal(email.emailImagesAllowed(mail({}), false, senders), true);
  assert.equal(email.emailImagesAllowed(mail({ email_auth: { dmarc: 'fail' } }), false, senders), false);
  assert.equal(email.emailImagesAllowed(mail({ email_self_spoof: true }), false, senders), false);
  assert.equal(email.emailImagesAllowed(mail({ email_auth: { dmarc: 'fail' } }), true, []), true);
  assert.equal(email.emailImagesAllowed(mail({}), false, []), false);
});

test('no sender warning without data', () => {
  assert.ok(!email.senderWarning(mail({})));
  assert.ok(!email.senderWarning(mail({ email_auth: { dmarc: 'pass' } })));
  assert.ok(email.senderWarning(mail({ email_auth: { dmarc: 'fail' } })));
  assert.ok(email.senderWarning(mail({ email_self_spoof: true })));
  assert.equal(
    email.senderWarning(mail({ email_self_spoof: true })),
    'This mail uses your own address, but Fedchat could not confirm that you sent it.',
  );
});

test('a reply uses the alias that received the mail', () => {
  const view = { to: [{ name: '', email: 'Sales@example.org' }], cc: [], bcc: [], from: [] };
  assert.equal(email.replyFromAddress(view, 'sam@example.org', ['sales@example.org']), 'sales@example.org');
  assert.equal(email.replyFromAddress(null, 'sam@example.org', ['sales@example.org']), 'sam@example.org');
});

test('userinfo tricks and punycode hosts are questioned whatever the text says', () => {
  const ask = email.linkMismatch;
  assert.equal(ask('the docs', 'https://paypal.com@evil.com/'), 'evil.com');
  assert.equal(ask('https://paypal.com@evil.com', 'https://evil.com/'), 'evil.com');
  assert.equal(ask('paypal.com@evil.com/login', 'https://evil.com/login'), 'evil.com');
  assert.equal(ask('Click here', 'https://xn--pple-43d.com/'), 'xn--pple-43d.com');
  assert.equal(ask('Write to us', 'mailto:ana@\u0430pple.com'), 'xn--pple-43d.com');
  assert.equal(ask('xn--pple-43d.com', 'https://xn--pple-43d.com/'), null);
  assert.equal(ask('ana@example.com', 'mailto:ana@example.com'), null);
});

test('a damaged drafts file is kept aside once and saving goes on', async () => {
  for (const stored of ['{not json', 'null', new Error('drafts_damaged: could not open')]) {
    const state = { sealed: null, aside: 0, notices: [] };
    let first = true;
    const store = drafts.createDraftStore({
      load: async () => {
        if (!first) return state.sealed;
        first = false;
        if (stored instanceof Error) throw stored;
        return stored;
      },
      save: async (json) => (state.sealed = json),
      setAside: async () => (state.aside++, 'compose-drafts.enc.damaged-1'),
      onNotice: (message) => message && state.notices.push(message),
      delay: 1,
    });
    await store.load();
    store.set('c', { body: 'typed afterwards' });
    await store.flush();
    assert.equal(state.aside, 1);
    assert.equal(state.notices.length, 1);
    assert.equal(JSON.parse(state.sealed).drafts.c.body, 'typed afterwards');
  }
});

test('a passing failure to read the drafts is retried, never treated as damage', async () => {
  let fail = true;
  let aside = 0;
  let sealed = JSON.stringify({ version: 1, drafts: { a: { body: 'old' } } });
  const store = drafts.createDraftStore({
    load: async () => {
      if (fail) throw new Error('could not read Fedchat\'s data key from the OS keyring');
      return sealed;
    },
    save: async (json) => (sealed = json),
    setAside: async () => (aside++, ''),
    delay: 1,
  });
  await store.load();
  fail = false;
  store.set('b', { body: 'new' });
  await store.flush();
  assert.equal(aside, 0);
  assert.deepEqual(Object.keys(JSON.parse(sealed).drafts).sort(), ['a', 'b']);
});

test('a large attachment is left out before any text is', async () => {
  const backing = storage();
  const store = drafts.createDraftStore(backing);
  await store.load();
  store.set('a', { email: true, body: 'MY LONG LETTER', sending: true,
    attachments: [{ id: '1', filename: 'v.mp4', data_base64: 'A'.repeat(17 * 1024 * 1024) }] });
  await store.flush();
  const saved = JSON.parse(backing.state.sealed).drafts.a;
  assert.equal(saved.body, 'MY LONG LETTER');
  assert.deepEqual(saved.lost, ['v.mp4']);
  assert.equal(saved.attachments, undefined);
});

test('a mail still held at quit comes back as not sent', async () => {
  const backing = storage(JSON.stringify({ version: 1, drafts: { a: { body: 'b', held: true, sendId: 'x' } } }));
  const store = drafts.createDraftStore(backing);
  await store.load();
  assert.match(store.get('a').error, /closed before this mail was sent/);
  assert.equal(store.get('a').uncertain, undefined);
});

test('the row of a send settles its draft', () => {
  const sent = { body: '<p>letter</p>', subject: 's', sendId: 'x', sentAs: JSON.stringify(['<p>letter</p>', 's']), uncertain: true, error: 'no answer' };
  assert.equal(drafts.settleDraft(sent, { status: 'sent', metadata: {} }), 'sent');
  const edited = drafts.settleDraft({ ...sent, body: '<p>letter, and more</p>' }, { status: 'sent', metadata: {} });
  assert.equal(edited.body, '<p>letter, and more</p>');
  assert.equal(edited.uncertain, false);
  const failed = drafts.settleDraft(sent, { status: 'failed', metadata: {} });
  assert.deepEqual([failed.body, failed.uncertain, failed.sendId], ['<p>letter</p>', false, 'x']);
  const never = drafts.settleDraft({ ...sent, sending: true }, null);
  assert.deepEqual([never.uncertain, never.notSent, never.error], [false, true, 'This mail was not sent.']);
  for (const row of [{ status: 'pending', metadata: {} }, { status: 'failed', metadata: { email_send_uncertain: true } }]) {
    assert.equal(drafts.settleDraft({ ...sent, uncertain: false }, row).uncertain, true);
  }
});

test('two drafts of one chat keep both texts', () => {
  const both = drafts.mergeDrafts(
    { email: true, body: '<p>here</p>', subject: 'mine' },
    { email: true, body: '<p>there</p>', subject: 'theirs', lost: ['f'], uncertain: true, sendId: 'x' }
  );
  assert.equal(both.body, '<p>here</p><p><br></p><p>there</p>');
  assert.deepEqual([both.subject, both.lost, both.uncertain, both.sendId], ['mine', ['f'], true, 'x']);
});

test('a draft from an older version learns whose it is', async () => {
  const backing = storage();
  const store = drafts.createDraftStore(backing);
  await store.load();
  assert.equal(store.identify((id) => (id === 'old' ? { account_id: 'm', email: true } : undefined)), true);
  assert.equal(store.get('old').email, true);
  store.prune([]);
  assert.equal(store.get('old'), undefined);
});

test('a reply keeps an empty line between the signature and the quote', () => {
  const quote = '<p><br></p><p>On Monday, Ana wrote:</p><blockquote>hi</blockquote>';
  globalThis.DOMParser = undefined;
  const block = '<div data-shuttle-signature="">Sam</div>';
  const out = email.withSignature(quote, 'Sam', quote);
  assert.ok(out.includes(`${block}<p><br></p><p>On Monday`), out);
});

test('where unsubscribing goes is what the core would pick', () => {
  const target = (u) => email.unsubscribeTarget({ http: null, mailto: null, one_click: false, ...u });
  assert.deepEqual(target({ mailto: 'mailto:Leave%40list.example,x@y.example?subject=a' }), { address: 'leave@list.example' });
  assert.deepEqual(target({ mailto: 'mailto:a@b.example', http: 'https://list.example/u', one_click: true }), { host: 'list.example' });
  assert.deepEqual(target({ http: 'https://list.example/u?q=1' }), { host: 'list.example' });
});

test('a draft read late joins what was written meanwhile instead of being dropped', async () => {
  let fail = true;
  let restored = 0;
  let sealed = JSON.stringify({ version: 1, drafts: { open: { body: 'LONG LETTER' }, typed: { body: 'old' } } });
  const store = drafts.createDraftStore({
    load: async () => {
      if (fail) throw new Error('keyring locked');
      return sealed;
    },
    save: async (json) => (sealed = json),
    onRestored: () => restored++,
    delay: 1,
  });
  await store.load();
  store.set('open', { body: '' });
  store.set('typed', { body: 'new' });
  fail = false;
  await store.flush();
  const saved = JSON.parse(sealed).drafts;
  assert.equal(restored, 1);
  assert.equal(saved[drafts.RESTORED + 'open'].body, 'LONG LETTER');
  assert.equal(saved[drafts.RESTORED + 'typed'].body, 'old');
  assert.equal(saved.typed.body, 'new');
});
