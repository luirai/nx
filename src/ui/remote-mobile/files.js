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
function localFile({reference,name}) {
  if (typeof reference !== 'string' || !/^[A-Za-z]:\\/.test(reference)) return false;
  const parts = reference.slice(3).split('\\');
  return parts.at(-1) === name && parts.every(part => part && !/[ .]$/.test(part)
    && !/[<>:"/|?*\x00-\x1f\x7f-\x9f\u061c\u200b\u200e\u200f\u202a-\u202e\u2060-\u206f\ufeff]|[^\S ]/u.test(part)
    && !/^(?:con|prn|aux|nul|conin\$|conout\$|(?:com|lpt)[1-9¹²³]) *(?:\.|$)/i.test(part));
}

// Picking a file is local. Nothing leaves the phone until the composer submits.
export function files(request) {
  const $ = id => document.getElementById(id);
  const status = $('fileStatus'), total = $('fileTotal'), cancel = $('cancelFiles');
  let session, run;
  const owns = active => active === run && session?.csrf === active.owner;
  function check(active) {
    if (!owns(active) || active.controller.signal.aborted || !active.current())
      throw new DOMException('Aborted','AbortError');
  }
  function message(text = '', error = false) {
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
  async function exchange(active, action, fields = {}) {
    check(active);
    const value = await request({id:active.id, action, ...fields}, active.controller.signal, active.owner);
    check(active);
    if (!value?.ok) throw Error(errors[value?.error] || '电脑未能完成文件传输。');
    return value;
  }
  async function waitForRelayBudget(signal) {
    // A relay chunk uses two requests (a write challenge and the chunk itself).
    // Leave room under the per-host rate limit for concurrent remote control.
    await new Promise(resolve => setTimeout(resolve, 220));
    if (signal.aborted) throw new DOMException('Aborted','AbortError');
  }
  async function send(items, current) {
    if (run || !current()) return false;
    const batch = items.filter(item => !item.reference);
    if (!batch.length) return true;
    const reason = validate(batch.map(item => item.file));
    if (reason) { message(reason, true); return false; }
    const active = run = {controller:new AbortController(), owner:session.csrf, current};
    const relay = session.route === 'relay';
    const size = batch.reduce((sum, item) => sum + item.file.size, 0);
    total.max = size || 1;
    total.value = 0;
    cancel.hidden = total.hidden = false;
    cancel.disabled = false;
    let completed = 0;
    try {
      for (const [index,item] of batch.entries()) {
        check(active);
        const {file} = item;
        const progress = n => {
          total.value = completed + n;
          message('发送附件 ' + (index + 1) + '/' + batch.length + ' · ' +
            Math.floor(total.value / total.max * 100) + '%');
        };
        active.id = transferId();
        progress(0);
        await exchange(active,'start',{name:file.name,size:file.size});
        for (let offset = 0; offset < file.size;) {
          if (relay) await waitForRelayBudget(active.controller.signal);
          check(active);
          const block = await file.slice(offset,offset + CHUNK).arrayBuffer();
          const result = await exchange(active,'chunk',{offset,bytes:pack(block)});
          if (result.received !== offset + block.byteLength) throw Error('电脑返回的接收进度不一致。');
          offset = result.received;
          progress(offset);
        }
        cancel.disabled = true;
        const result = await exchange(active,'finish');
        active.id = null;
        if (!localFile(result)) throw Error('电脑未返回可用的附件路径，请检查电脑端版本。');
        // Keep completed references in this draft only. Retrying an interrupted
        // later file must not duplicate earlier ones on the PC.
        item.reference = result.reference;
        item.name = result.name;
        item.file = null;
        completed += file.size;
        cancel.disabled = false;
      }
      check(active);
      message();
      return true;
    } catch (error) {
      if (owns(active) && current()) {
        const stopped = active.controller.signal.aborted;
        message(stopped ? '发送已取消，附件仍在草稿中' : error?.message || '文件发送失败，请重试。', !stopped);
      }
      return false;
    } finally {
      if (active.id && owns(active)) {
        try { await request({action:'cancel',id:active.id},undefined,active.owner); } catch {}
      }
      if (owns(active)) {
        run = undefined;
        total.hidden = cancel.hidden = true;
      }
    }
  }
  function stop() {
    if (!run) return;
    cancel.disabled = true;
    run.controller.abort();
  }
  cancel.onclick = stop;
  return {stop, send, message, validate, enabled, bind(next) {
    if (session?.csrf !== next.csrf) {
      stop();
      run = undefined;
      total.hidden = cancel.hidden = true;
      message();
    }
    session = next;
  }};
}
