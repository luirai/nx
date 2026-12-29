import {announcePill,clearPill} from './surface.js?v=__NXV__';

const CHUNK = 24 * 1024;
const MAX_FILE = 25 * 1024 * 1024;
const MAX_BATCH = 10;
const errors = {
  upload_name: '文件名包含电脑端不支持的字符，请重命名后重试。',
  upload_size: '单个文件不能超过 25 MiB。',
  upload_busy: '电脑正在接收文件，请稍后重试。',
  upload_storage: '电脑无法保存文件，请检查数据目录权限和剩余空间。',
  upload_gone: '文件传输已过期，请重新发送。',
  upload_duplicates: '同名文件过多，请重命名后重试。',
};
const transferId = () => Array.from(crypto.getRandomValues(new Uint8Array(16)),
  byte => byte.toString(16).padStart(2, '0')).join('');
const pack = bytes => btoa(String.fromCharCode(...new Uint8Array(bytes)))
  .replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');

// Use the final desktop name, including any suffix added to avoid a collision.
// A display location, network share or multiline string is not a file reference.
export function localFile({reference,name}) {
  if (typeof reference !== 'string' || !/^[A-Za-z]:\\/.test(reference)) return false;
  const parts = reference.slice(3).split('\\');
  return parts.at(-1) === name && parts.every(part => part && !/[ .]$/.test(part)
    && !/[<>:"/|?*\x00-\x1f\x7f-\x9f\u061c\u200b\u200e\u200f\u202a-\u202e\u2060-\u206f\ufeff]|[^\S ]/u.test(part)
    && !/^(?:con|prn|aux|nul|conin\$|conout\$|(?:com|lpt)[1-9¹²³]) *(?:\.|$)/i.test(part));
}

// The host stages one file per owner. Each request retains its own id and offset.
export function files(request) {
  const status = document.getElementById('fileStatus');
  let session, run, paused, removal, nextRelay = 0;
  const belongs = upload => upload && upload.owner === session?.csrf &&
    upload.scope === session?.draftScope && upload.route === session?.route;
  const owns = active => active === run && belongs(active);
  function check(active) {
    if (!owns(active) || active.controller.signal.aborted || !active.current())
      throw new DOMException('Aborted','AbortError');
  }
  function message(text = '', error = false) {
    if(text)announcePill({key:'transfer',text});
    else clearPill('transfer');
    status.textContent = text;
    status.hidden = !text;
    status.classList.toggle('inline-error', error);
  }
  function enabled() {
    return !!(session?.write && session.capabilities?.fileUpload && request);
  }
  function validate(batch, existing = 0) {
    if (!enabled()) return '当前连接无法发送附件';
    if (batch.length + existing > MAX_BATCH) return '每次最多选择 10 个文件。';
    if (batch.some(file => file.size > MAX_FILE)) return errors.upload_size;
  }
  function delay(signal, ms) {
    return new Promise(resolve => {
      const timer = setTimeout(done, ms);
      function done() {
        clearTimeout(timer);
        signal.removeEventListener('abort', done);
        resolve();
      }
      signal.addEventListener('abort', done, {once:true});
    });
  }
  async function exchange(active, action, fields = {}) {
    check(active);
    // One relay write uses a challenge and a POST. Space their starts, counting
    // time already spent on the network towards the 205 ms interval.
    if (active.route === 'relay') {
      const remaining = nextRelay - performance.now();
      if (remaining > 0) await delay(active.controller.signal, remaining);
      check(active);
      nextRelay = performance.now() + 205;
    }
    const controller = new AbortController();
    const abort = () => controller.abort();
    const signal = active.controller.signal;
    signal.addEventListener('abort', abort, {once:true});
    const timer = setTimeout(abort, active.route === 'relay' ? 28000 : 13000);
    try {
      return await request({id:active.item.upload.id, action, ...fields}, controller.signal, active.owner);
    } finally {
      clearTimeout(timer);
      signal.removeEventListener('abort', abort);
      check(active);
    }
  }
  function forget(item) {
    if (paused === item.upload) paused = undefined;
    delete item.upload;
  }
  // Only the explicit Cancel and Remove buttons discard staged bytes.
  async function remove(item) {
    if (!item?.upload) return;
    const upload = item.upload;
    forget(item);
    if (!belongs(upload)) return;
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 8000);
    try { await request({action:'cancel', id:upload.id}, controller.signal, upload.owner); } catch {}
    finally { clearTimeout(timer); }
  }
  async function sendFile(active, item, progress) {
    const {file} = item;
    active.item = item;
    const resumable = session.capabilities.uploadResume === true;
    if (item.upload && !belongs(item.upload)) throw Error('连接已变更，请重新选择附件。');
    let probe = resumable && !!item.upload;
    const upload = item.upload ??= {
      id:transferId(), owner:active.owner, scope:active.scope, route:active.route,
      received:0, sent:0, started:false, finishing:false,
    };
    let retries = 0;
    progress(upload.received);
    while (true) {
      check(active);
      let action, fields;
      if (probe) action = 'progress';
      else if (!upload.started) {
        action = 'start';
        fields = {name:file.name, size:file.size};
      } else if (upload.received < file.size) {
        action = 'chunk';
        const offset = upload.received;
        const block = await file.slice(offset,offset + CHUNK).arrayBuffer();
        check(active);
        upload.sent = offset + block.byteLength;
        fields = {offset, bytes:pack(block)};
      } else {
        action = 'finish';
        upload.finishing = true;
      }
      let value;
      try {
        value = await exchange(active, action, fields);
      } catch (error) {
        check(active);
        if (error?.terminal || (error?.status && error.status < 500 &&
            ![408,429].includes(error.status))) throw error;
        if (!resumable || retries >= 3) throw Error('传输中断，附件已保留，点附件重试。');
        // Query before retrying any write. In particular, a lost finish
        // response may already refer to a collision-renamed desktop file.
        probe = true;
        await delay(active.controller.signal, 300 * 2 ** retries++);
        continue;
      }
      check(active);
      probe = false;
      if (!value?.ok) {
        if (value?.error === 'upload_gone') {
          // The start itself never reached the host. No bytes were sent.
          if (action === 'progress' && !upload.started) continue;
          forget(item);
          if (upload.finishing) throw Error('无法确认附件是否已保存，请先核对电脑收件箱。');
        } else if (action === 'start') forget(item);
        throw Error(errors[value?.error] || '电脑未能完成文件传输。');
      }
      if (action === 'finish' || (action === 'progress' && value.done === true)) {
        if (!upload.finishing || !localFile(value))
          throw Error('电脑未返回可用的附件路径，请检查电脑端版本。');
        // The input channel is never retried by this loop.
        item.reference = value.reference;
        item.name = value.name;
        item.file = null;
        forget(item);
        return;
      }
      upload.started = true;
      if (action !== 'start') {
        // A dropped reply can account for at most the one in-flight chunk.
        if (value.received !== upload.sent && !(action === 'progress' && value.received === upload.received))
          throw Error('电脑返回的接收进度不一致。');
        upload.received = value.received;
        progress(upload.received);
      }
    }
  }
  async function send(item, current, progress) {
    if (run || !current() || !enabled()) return false;
    const active = run = {controller:new AbortController(), owner:session.csrf,
      scope:session.draftScope, route:session.route, current, item};
    try {
      if (removal) await removal;
      check(active);
      await sendFile(active,item,progress);
      check(active);
      return true;
    } catch (error) {
      if (owns(active) && current()) {
        if (item.upload) paused = item.upload;
        item.failed = true;
        message(error?.message || '文件发送失败，请重试。', true);
      }
      return false;
    } finally {
      if (owns(active)) run = undefined;
    }
  }
  function stop() {
    if (!run) return;
    if (run.item?.upload) paused = run.item.upload;
    run.controller.abort();
    run = undefined;
  }
  return {stop, send, message, validate, enabled,
    remove(item) {
      if (run?.item === item) stop();
      if (item.upload) removal = remove(item);
    },
    get transferring() { return !!run || !!paused; },
    bind(next) {
      if (session?.csrf !== next.csrf || session?.draftScope !== next.draftScope || session?.route !== next.route) {
        stop();
        paused = removal = undefined;
        message();
      }
      session = next;
    }
  };
}
