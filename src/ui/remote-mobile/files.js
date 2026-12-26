import {el, button, showPercent} from './control.js?v=__NXV__';
import {icon} from './icons.js?v=__NXV__';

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
const number = bytes => bytes < 1024 ? bytes + ' B' : bytes < 1024 ** 2
  ? (bytes / 1024).toFixed(1) + ' KB' : (bytes / 1024 ** 2).toFixed(1) + ' MB';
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

export function files(request) {
  const $ = id => document.getElementById(id);
  const input = $('fileInput'), list = $('selectedFiles'), send = $('sendFiles'), status = $('fileStatus');
  const choose = $('chooseFiles'), cancel = $('cancelFiles'), panel = $('fileProgressPanel');
  const current = $('fileCurrent'), total = $('fileTotal'), saved = $('savedFiles');
  const sheet = $('fileSheet');
  let session, selected = [], run;
  const owns = active => active === run && session?.csrf === active.owner;
  function check(active) {
    if (!owns(active) || active.controller.signal.aborted) throw new DOMException('Aborted','AbortError');
  }

  function message(text, error = false) {
    status.textContent = text;
    status.hidden = !text;
    status.classList.toggle('inline-error', error);
  }
  function enabled() {
    return !!(session?.write && session.capabilities?.fileUpload && request);
  }
  function render() {
    list.replaceChildren();
    for (const file of selected) {
      const row = el('file-row'), info = el('file-info'), name = el('file-name', file.name);
      name.title = file.name;
      const remove = button('icon-button', '', () => {
        selected = selected.filter(candidate => candidate !== file);
        message('');
        render();
      });
      remove.setAttribute('aria-label', '移除 ' + file.name);
      remove.disabled = !!run;
      remove.append(icon('close'));
      info.append(name, el('', number(file.size), 'small'));
      row.append(info, remove);
      list.append(row);
    }
    choose.disabled = !!run;
    choose.parentElement.hidden = send.hidden = !!run;
    send.disabled = !enabled() || !!run || !selected.length || selected.some(file => file.size > MAX_FILE);
    cancel.hidden = !selected.length && !run;
    cancel.disabled = !!run?.finishing || !!run?.controller.signal.aborted;
    cancel.textContent = run ? '取消上传' : '清空';
  }
  function progress(file, index, count, received, completed, size) {
    panel.hidden = false;
    current.max = file.size || 1;
    current.value = received;
    total.max = size || 1;
    total.value = completed + received;
    const batch = count > 1;
    $('fileBatch').hidden = !batch;
    $('fileCurrentLabel').textContent = batch ? (index + 1) + '/' + count + ' · ' + file.name : file.name;
    showPercent($('filePercent'), file.size ? Math.floor(received * 100 / file.size) : 0, !received);
    $('fileCurrentSize').textContent = number(received) + ' / ' + number(file.size);
    if (batch) $('fileTotalSize').textContent = number(completed + received) + ' / ' + number(size);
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
  async function start() {
    if (send.disabled || run) return;
    const active = run = {controller:new AbortController(), owner:session.csrf, relay:session.route === 'relay'};
    sheet.dispatchEvent(new CustomEvent('uploadstart',{detail:active}));
    const batch = [...selected], size = batch.reduce((sum, file) => sum + file.size, 0);
    let completed = 0, count = 0, added = 0, complete = false, references = false;
    function summary() {
      if (!count) return '';
      if (!references) return '已保存 ' + count + ' 个文件。';
      return count + ' 个文件已存入电脑收件箱。' +
        (added ? added + ' 个已加入草稿，尚未发送。' : '未加入草稿。');
    }
    saved.replaceChildren();
    $('fileLocation').textContent = '';
    message('');
    render();
    try {
      for (const [index,file] of batch.entries()) {
        check(active);
        active.id = transferId();
        progress(file,index,batch.length,0,completed,size);
        await exchange(active,'start',{name:file.name,size:file.size});
        for (let offset = 0; offset < file.size;) {
          if (active.relay) await waitForRelayBudget(active.controller.signal);
          if (active.controller.signal.aborted) throw new DOMException('Aborted','AbortError');
          const block = await file.slice(offset,offset + CHUNK).arrayBuffer();
          const result = await exchange(active,'chunk',{offset,bytes:pack(block)});
          if (result.received !== offset + block.byteLength) throw Error('电脑返回的接收进度不一致。');
          offset = result.received;
          progress(file,index,batch.length,offset,completed,size);
        }
        active.finishing = true;
        cancel.disabled = true;
        const result = await exchange(active,'finish');
        check(active);
        active.id = null;
        active.finishing = false;
        cancel.disabled = false;
        completed += file.size;
        count++;
        selected = selected.filter(candidate => candidate !== file);
        const row = el('saved-file');
        row.append(icon('check'), el('file-name',result.name,'span'));
        saved.append(row);
        $('fileLocation').textContent = result.location;
        if (result.reference != null) references = true;
        if (localFile(result) && active.attach?.({reference:result.reference,name:result.name,file}) === true) added++;
      }
      complete = true;
      message(summary());
    } catch (error) {
      if (owns(active)) {
        const cancelled = active.controller.signal.aborted;
        message(summary() + (cancelled ? '上传已取消。' : error?.message || '文件上传失败，请重试。'), !cancelled);
      }
    } finally {
      if (active.id && owns(active)) {
        try { await request({action:'cancel',id:active.id},undefined,active.owner); } catch {}
      }
      if (owns(active)) {
        run = undefined;
        panel.hidden = true;
        render();
        sheet.dispatchEvent(new CustomEvent('uploadend',{detail:{added,complete}}));
      }
    }
  }
  function stop() {
    run?.controller.abort();
  }
  choose.onclick = () => input.click();
  send.onclick = start;
  cancel.onclick = () => {
    if (run) {
      stop();
      cancel.disabled = true;
      message('正在取消…');
    } else {
      selected = [];
      input.value = '';
      message('');
      render();
    }
  };
  input.onchange = () => {
    if (run) return;
    const picked = Array.from(input.files);
    input.value = '';
    if (picked.length > MAX_BATCH) return message('每次最多选择 10 个文件。',true);
    selected = picked;
    saved.replaceChildren();
    $('fileLocation').textContent = '';
    if (selected.some(file => file.size > MAX_FILE)) message(errors.upload_size,true);
    else message('');
    render();
  };
  render();
  return {stop, bind(next) {
    if (session?.csrf !== next.csrf) {
      stop();
      run = undefined;
      panel.hidden = true;
      selected = [];
      saved.replaceChildren();
      $('fileLocation').textContent = '';
    }
    session = next;
    $('fileTarget').textContent = next.hostName ? '发送至 ' + next.hostName : '';
    if (!run) message(enabled() ? '' :
      next.write ? '请更新电脑端以发送文件。' : '此设备没有发送文件的权限。');
    render();
  }};
}
